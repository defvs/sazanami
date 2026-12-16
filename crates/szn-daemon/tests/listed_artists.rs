//! Artists from the lists of MusicBrainz Picard's multi-valued tags (SPEC §10, Library browsing): a credit whose
//! files list its artists (`ARTISTS` for `ARTIST`, `ALBUMARTISTS` for `ALBUMARTIST`) splits as listed, in a folder no
//! one signed (its files' tags), in a signed release (its tags snapshot) and on a node that only synced the record;
//! a list that does not match its credit is not used, and without lists the rules split. Synthetic FLAC files written
//! by this workspace's encoder at test time (no tool needed) and hand-made records.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use common::daemon::{Daemon, SLOW};
use common::wait_for;
use libp2p::PeerId;
use serde_json::{Value, json};
use szn_audio::flacmeta::{self, Keep, VorbisComment};
use szn_daemon::catalog::{self, query};
use szn_daemon::config::Config;
use szn_daemon::net::quota::QuotaEntries;
use szn_daemon::state::{self, Node, Paths, RootSource};
use szn_fixtures::{Rip, RipSpec, write_rip};
use szn_model::codec::blob_hash;
use szn_model::conformance::{T0, TestIdentity, test_release};
use szn_model::store::EntryStore;
use szn_model::{BlobStore, EntryBody, FileRole, PcmId, SignedEntry, TagsFile, TagsSnapshot};
use szn_net::feed::{self, FeedSessions};
use szn_net::wire::FeedRequest;
use szn_store::Store;

/// A credit the rules split into "Aster Vale" and "Brin Holloway & Cato Reyes" (neither of those is credited alone).
const CREDIT: &str = "Aster Vale feat. Brin Holloway & Cato Reyes";
const LISTED: [&str; 3] = ["Aster Vale", "Brin Holloway", "Cato Reyes"];

/// A digital rip (no log or cue) of three short tracks with their own audio for each `seed`, in `lib/<album>`, whose
/// files credit `credit` and carry `extra` comments.
fn rip(lib: &Path, seed: u32, album: &str, credit: &str, extra: &[String]) -> Rip {
    let spec = RipSpec {
        artist: credit.into(),
        album: album.into(),
        log: None,
        cue: false,
        ..szn_fixtures::album(seed, 3, 2)
    };
    let rip = write_rip(&lib.join(album), &spec).unwrap();
    for f in &rip.audio {
        add_comments(&rip.dir.join(f), extra);
    }
    rip
}

/// Adds comments to the VORBIS_COMMENT block of a FLAC file.
fn add_comments(path: &Path, comments: &[String]) {
    let bytes = std::fs::read(path).unwrap();
    let meta = flacmeta::read_meta(&mut &bytes[..], Keep::All).unwrap();
    let mut blocks = meta.blocks.clone();
    let vc = blocks.iter_mut().find(|b| b.kind == flacmeta::VORBIS_COMMENT).unwrap();
    let mut c = VorbisComment::parse(&vc.data).unwrap();
    c.comments.extend(comments.iter().map(|s| s.as_bytes().to_vec()));
    vc.data = c.to_bytes();
    let mut out = flacmeta::write_header(&meta.streaminfo_raw, &blocks).unwrap();
    out.extend_from_slice(&bytes[meta.audio_offset as usize..]);
    std::fs::write(path, out).unwrap();
}

fn comments(name: &str, values: &[&str]) -> Vec<String> {
    values.iter().map(|v| format!("{name}={v}")).collect()
}

/// A query value with its spaces and `&` escaped.
fn esc(s: &str) -> String {
    s.replace('%', "%25").replace(' ', "%20").replace('&', "%26")
}

fn names(v: &Value) -> Vec<String> {
    let mut out: Vec<String> =
        v["items"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap().to_owned()).collect();
    out.sort();
    out
}

fn sorted(list: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = list.iter().map(|s| s.to_string()).collect();
    out.sort();
    out
}

/// Adds `dir` as a library folder and waits for its scan to index `tracks` tracks.
fn add_scanned(d: &Daemon, dir: &Path, tracks: u64) {
    d.post("/api/library/add", json!({ "path": dir, "shared": false }));
    let done = || {
        let all = d.get("/api/library");
        let f = all["folders"].as_array().unwrap().iter().find(|f| f["path"] == json!(dir)).cloned();
        f.is_some_and(|f| !f["last_report"].is_null() && f["scanning"].is_null() && f["tracks"] == json!(tracks))
    };
    assert!(wait_for(SLOW, done).is_some(), "{}", d.get("/api/library"));
}

/// The classes of the releases an artist's page lists as its own.
fn classes(d: &Daemon, name: &str) -> Vec<String> {
    let a = d.get(&format!("/api/artist?name={}", esc(name)));
    a["releases"].as_array().unwrap().iter().map(|r| r["class"].as_str().unwrap().to_owned()).collect()
}

/// A folder whose files list the artists of their credit (`ARTISTS`), and one whose list misses a name of its
/// credit: as local releases, the first splits as listed and the second by the rules. Signed, the first keeps its
/// artists, also once its folder is out of the library (only the record's tags snapshot lists them then).
#[test]
fn listed_artists_of_folders_and_signed_releases() {
    let d = Daemon::start("");
    let lib = szn_sys::path::canonical(d.dir("lib")).unwrap();
    let picard = rip(&lib, 1, "Tidal Index", CREDIT, &comments("ARTISTS", &LISTED));
    let stale = "Dara Quill feat. Esme Ward & Finn Hale";
    rip(&lib, 2, "Paper Harbor", stale, &comments("ARTISTS", &["Dara Quill", "Esme Ward"]));
    add_scanned(&d, &lib, 6);

    let want_local = sorted(&["Aster Vale", "Brin Holloway", "Cato Reyes", "Dara Quill", "Esme Ward & Finn Hale"]);
    assert_eq!(names(&d.get("/api/browse?kind=artists")), want_local);
    for name in LISTED {
        assert_eq!(classes(&d, name), ["local"], "{name}");
    }
    let rel = &d.get(&format!("/api/browse?kind=releases&artist={}", esc("Cato Reyes")))["items"][0];
    let page = d.get(&format!("/api/release/{}", rel["id"].as_str().unwrap()));
    assert_eq!(page["credits"], json!(LISTED), "{page}");
    assert_eq!(rel["credits"], json!(LISTED), "{rel}");
    assert_eq!(page["discs"][0]["tracks"][0]["credits"], json!(LISTED), "{page}");
    assert!(
        d.get_refused(&format!("/api/artist?name={}", esc("Brin Holloway & Cato Reyes")), 400).contains("no artist")
    );

    let (id, v) = d.import(&picard.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert!(s["entry"].is_string(), "{s}");
    assert_eq!(names(&d.get("/api/browse?kind=artists")), want_local);
    for name in LISTED {
        assert_eq!(classes(&d, name), ["own"], "{name}");
    }
    let rel = &d.get(&format!("/api/browse?kind=releases&artist={}", esc("Aster Vale")))["items"][0];
    let page = d.get(&format!("/api/release/{}", rel["id"].as_str().unwrap()));
    assert_eq!(page["credits"], json!(LISTED), "{page}");

    // Out of the library: the record's tags snapshot still lists them.
    d.post("/api/library/remove", json!({ "path": lib }));
    assert!(wait_for(SLOW, || d.get("/api/browse?kind=releases")["total"] == json!(1)).is_some());
    assert_eq!(names(&d.get("/api/browse?kind=artists")), sorted(&LISTED));
    let a = d.get(&format!("/api/artist?name={}", esc("Brin Holloway")));
    assert_eq!((a["releases"].as_array().unwrap().len(), a["tracks"]["total"].clone()), (1, json!(3)), "{a}");
}

/// A new node in `dir`.
fn node_in(dir: &Path) -> Arc<Node> {
    let data = dir.join("data");
    state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    std::fs::write(&config, "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\n").unwrap();
    Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap()
}

fn artists(node: &Arc<Node>) -> Vec<String> {
    let q: query::BrowseQuery = serde_json::from_value(json!({ "kind": "artists" })).unwrap();
    names(&query::browse(node, &catalog::get(node).unwrap(), &q).unwrap())
}

/// A record of `a` whose album credit lists its artists (`ALBUMARTISTS`) and whose tracks' credit does (`ARTISTS`) in
/// its tags snapshot; the snapshot's bytes.
fn listed_record(a: &TestIdentity) -> (SignedEntry, Vec<u8>) {
    let album = "Brin Holloway x Cato Reyes";
    let ids: Vec<PcmId> = (1..=2u8).map(|n| PcmId([n; 32])).collect();
    let files = (1..=2)
        .map(|n| {
            let mut c = vec![format!("ALBUMARTIST={album}"), format!("ARTIST={CREDIT}"), format!("TRACKNUMBER={n}")];
            c.extend(comments("ARTISTS", &LISTED));
            c.extend(comments("ALBUMARTISTS", &["Brin Holloway", "Cato Reyes"]));
            TagsFile {
                path: Some(format!("0{n}.flac")),
                disc: None,
                n: None,
                vendor: Vec::new(),
                comments: c.into_iter().map(String::into_bytes).collect(),
                pictures: Vec::new(),
                cuesheet: None,
            }
        })
        .collect();
    let bytes = TagsSnapshot { v: 1, files }.to_cbor();
    let mut r = test_release("Glass Relay", &ids, None, &[(FileRole::Tags, blob_hash(&bytes), bytes.len() as u64)]);
    r.artist = album.into();
    for t in r.discs.iter_mut().flat_map(|d| &mut d.tracks) {
        t.artist = Some(CREDIT.into());
    }
    (a.sign(T0 + 10, EntryBody::Release(Box::new(r))), bytes)
}

/// The artists a synced record lists, on a node that does not hold its audio: synced with its tags snapshot through
/// the real `/szn/feed/1` code, they split as listed; held without its snapshot, by the rules, until the snapshot
/// arrives.
#[test]
fn synced_records_list_their_artists() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let a = TestIdentity::new(70);
    let peer = Arc::new(Store::open(&dir.path().join("peer.sqlite")).unwrap());
    let (entry, bytes) = listed_record(&a);
    peer.put(&bytes).unwrap();
    peer.insert_all(&[a.device_entry(T0), entry.clone()]).unwrap();

    let node = node_in(&dir.path().join("follower"));
    node.store.follow(&a.key()).unwrap();
    let quota = Arc::new(QuotaEntries::new(node.store.clone()));
    let plan = quota.refresh().unwrap();
    let sessions = Arc::new(FeedSessions::default());
    let me = PeerId::random();
    let mut blobs = 0;
    for (n, (authors, types)) in plan.sessions().into_iter().enumerate() {
        let (sessions, server) = (sessions.clone(), peer.clone());
        let entries: Arc<dyn EntryStore> = quota.clone();
        let store: Arc<dyn BlobStore> = node.store.clone();
        let r = rt
            .block_on(feed::sync_typed(entries, store, authors, types, n as u64, move |req| {
                let (sessions, server) = (sessions.clone(), server.clone());
                async move {
                    Ok(match req {
                        FeedRequest::Reconcile { session, authors, msg, types } => sessions.reconcile_typed(
                            &*server,
                            me,
                            session,
                            &authors,
                            types.as_deref(),
                            &msg.0,
                            Instant::now(),
                        ),
                        FeedRequest::Get { ids } => feed::get(&*server, &*server, &ids),
                    })
                }
            }))
            .unwrap();
        blobs += r.blobs;
    }
    assert_eq!(blobs, 1, "the tags snapshot came with the record");
    assert_eq!(artists(&node), sorted(&LISTED));
    let q: query::BrowseQuery = serde_json::from_value(json!({ "kind": "releases" })).unwrap();
    let rels = query::browse(&node, &catalog::get(&node).unwrap(), &q).unwrap();
    assert_eq!((rels["total"].clone(), rels["items"][0]["class"].clone()), (json!(1), json!("net")), "{rels}");

    // Held without its snapshot: the rules, until the snapshot is stored.
    let other = node_in(&dir.path().join("other"));
    for e in [a.device_entry(T0), entry] {
        other.submit(&e).unwrap();
    }
    assert_eq!(
        artists(&other),
        sorted(&["Aster Vale", "Brin Holloway & Cato Reyes", "Brin Holloway x Cato Reyes"]),
        "no snapshot: the rules"
    );
    other.store.put(&bytes).unwrap();
    assert_eq!(artists(&other), sorted(&LISTED), "the snapshot arrived");
}
