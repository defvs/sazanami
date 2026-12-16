//! Library browsing (SPEC §10, Library browsing): `GET /api/browse`, `GET /api/release/{id}`, `GET /api/artist` and
//! the user rows of `GET /api/key/{key}`, on a node with signed records of keys in every class and a synthetic
//! library index (no audio needed). `browse_speed` (ignored) times the routes on a big synthetic store.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use common::daemon::Daemon;
use serde_json::{Value, json};
use szn_daemon::actions;
use szn_daemon::catalog::{self, pages, query};
use szn_daemon::config::Config;
use szn_daemon::state::{self, Node, Paths, RootSource};
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::{
    BlobStore, EntryBody, FileRole, KeyRole, Note, NoteKind, NoteTarget, PcmFormat, PcmId, Profile, PublicKey, Release,
    ReleaseFile, Retract, TagsFile, TagsSnapshot, Trust, key_to_text, version_id,
};
use szn_store::{LibraryFile, TrackLocation};

/// A new node in `dir`.
fn node_in(dir: &Path) -> Arc<Node> {
    let data = dir.join("data");
    state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    std::fs::write(&config, "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\n").unwrap();
    Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap()
}

fn pcm(n: u16, k: u16) -> PcmId {
    let mut b = [0u8; 32];
    b[..2].copy_from_slice(&n.to_le_bytes());
    b[2..4].copy_from_slice(&k.to_le_bytes());
    b[31] = 0x5a;
    PcmId(b)
}

fn pcms(n: u16, count: u16) -> Vec<PcmId> {
    (0..count).map(|k| pcm(n, k)).collect()
}

/// A release: a CD (44.1 kHz) or a digital one at `format`.
fn release(title: &str, artist: &str, ids: &[PcmId], cd: bool, date: Option<&str>, format: (u32, u16)) -> Release {
    let toc: Vec<u32> = (0..ids.len() as u32).map(|i| i * 20_000).collect();
    let mut r = test_release(title, ids, cd.then_some(toc.as_slice()), &[]);
    r.artist = artist.into();
    r.date = date.map(str::to_owned);
    for t in r.discs.iter_mut().flat_map(|d| &mut d.tracks) {
        if !cd {
            (t.rate, t.bits) = format;
        }
        t.frames = u64::from(t.rate) * 60 * (1 + u64::from(t.n));
    }
    r
}

/// A tags snapshot of `r` (SPEC §5) with the usual tags of each track's file, and `ALBUMARTISTS` values when given.
fn tags_snapshot(r: &Release, albumartists: &[&str]) -> Vec<u8> {
    let files = r
        .discs
        .iter()
        .flat_map(|d| &d.tracks)
        .map(|t| {
            let mut c = vec![
                format!("TITLE={}", t.title.as_deref().unwrap_or_default()),
                format!("ARTIST={}", t.artist.as_deref().unwrap_or(&r.artist)),
                format!("ALBUM={}", r.title),
                format!("ALBUMARTIST={}", r.artist),
                format!("DATE={}", r.date.as_deref().unwrap_or_default()),
                format!("TRACKNUMBER={}", t.n),
                "GENRE=Electronic".to_owned(),
                "COMMENT=Ripped with care".to_owned(),
            ];
            c.extend(albumartists.iter().map(|a| format!("ALBUMARTISTS={a}")));
            TagsFile {
                path: t.path.clone(),
                disc: None,
                n: None,
                vendor: b"reference libFLAC 1.4.3 20230623".to_vec(),
                comments: c.into_iter().map(String::into_bytes).collect(),
                pictures: Vec::new(),
                cuesheet: None,
            }
        })
        .collect();
    TagsSnapshot { v: 1, files }.to_cbor()
}

fn key_text(k: &PublicKey) -> String {
    key_to_text(k, KeyRole::Identity)
}

/// Adds a library file holding one track.
fn put(node: &Node, root: i64, path: &str, pcm_id: PcmId, format: PcmFormat) {
    let f = LibraryFile {
        root,
        path: PathBuf::from(path),
        member: None,
        name: None,
        size: 20_000_000,
        mtime_ms: T0,
        crc32: None,
        blake3: None,
        audio_hash: None,
    };
    let id = node.store.put_file(&f, T0).unwrap();
    let t = TrackLocation { start: 0, stop: None, pcm_id, format, frames: 44_100 * 120 };
    node.store.set_tracks(id, &[t]).unwrap();
}

/// Puts a key's entry on the node.
fn submit(node: &Node, e: &szn_model::SignedEntry) {
    let (_, out) = node.submit(e).unwrap();
    assert!(matches!(out, szn_model::store::InsertOutcome::Stored), "{out:?}");
}

fn browse(node: &Arc<Node>, q: &str) -> Value {
    let q: query::BrowseQuery = serde_urlencoded(q);
    query::browse(node, &catalog::get(node).unwrap(), &q).unwrap()
}

fn browse_err(node: &Arc<Node>, q: &str) -> String {
    let q: query::BrowseQuery = serde_urlencoded(q);
    format!("{:#}", query::browse(node, &catalog::get(node).unwrap(), &q).unwrap_err())
}

/// A query string as axum's `Query` reads it.
fn serde_urlencoded<T: serde::de::DeserializeOwned>(q: &str) -> T {
    let pairs: BTreeMap<String, String> = q
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (k.to_owned(), v.to_owned())
        })
        .collect();
    let mut m = serde_json::Map::new();
    for (k, v) in pairs {
        let v = match (k.as_str(), v.parse::<u64>()) {
            ("offset" | "limit", Ok(n)) => json!(n),
            _ => json!(v),
        };
        m.insert(k, v);
    }
    serde_json::from_value(Value::Object(m)).unwrap()
}

fn titles(items: &Value) -> Vec<String> {
    items.as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap_or_default().to_owned()).collect()
}

fn names(items: &Value) -> Vec<String> {
    items.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap_or_default().to_owned()).collect()
}

/// Identities of the test library: A followed, B trusted, C unknown, X blocked.
struct Keys {
    a: TestIdentity,
    b: TestIdentity,
    c: TestIdentity,
    x: TestIdentity,
}

/// The test library. Records: own "Morning Tide" (Lumen Drift, track 2 feat. Søren Lykke; CD 2019, in the shared
/// folder); A's "Harbor Lights" (Kōzō Arai & Anaïs Ferrand, 24/96 2021, in the private folder), "Solo Works"
/// (Anaïs Ferrand, 2018), "Twice Signed" (also signed by C as "Twice Signed (C)"; 2005); B's "Night Bus" (Simon &
/// Garfunkel, CD 1970, shared folder); C's "Unknown Shores" (Null & Void, undated); A's "Various Hits" (Various
/// Artists, tracks by Lumen Drift and Harbor Kid, one track of Morning Tide); X's "Blocked Album". A local folder
/// "Folder Artist - Folder Album" (two tracks) that no one signed.
fn library(node: &Arc<Node>, dir: &Path) -> Keys {
    let k =
        Keys { a: TestIdentity::new(11), b: TestIdentity::new(12), c: TestIdentity::new(13), x: TestIdentity::new(14) };
    for (i, id) in [&k.a, &k.b, &k.c, &k.x].into_iter().enumerate() {
        submit(node, &id.device_entry(T0 + i as u64));
    }
    node.store.follow(&k.a.key()).unwrap();
    actions::register(node, "trust", &key_text(&k.b.key()), None, None).unwrap();
    actions::register(node, "block", &key_text(&k.x.key()), None, None).unwrap();
    let profile = |id: &TestIdentity, name: &str| {
        id.sign(T0 + 50, EntryBody::Profile(Profile { name: name.into(), about: None, avatar: None }))
    };
    submit(node, &profile(&k.a, "Alice Archive"));
    submit(node, &profile(&k.b, "Bea"));
    // A trusts B.
    submit(node, &k.a.sign(T0 + 60, EntryBody::Trust(Trust { key: k.b.key(), note: None })));

    let mut tide = release("Morning Tide", "Lumen Drift", &pcms(1, 3), true, Some("2019-05-01"), (44100, 16));
    tide.discs[0].tracks[1].artist = Some("Lumen Drift feat. Søren Lykke".into());
    node.publish(EntryBody::Release(Box::new(tide))).unwrap();
    let rel = |id: &TestIdentity, ts: u64, r: Release| {
        let e = id.sign(T0 + ts, EntryBody::Release(Box::new(r)));
        submit(node, &e);
        id_of(&e)
    };
    rel(
        &k.a,
        100,
        release("Harbor Lights", "Kōzō Arai & Anaïs Ferrand", &pcms(2, 4), false, Some("2021"), (96000, 24)),
    );
    rel(&k.a, 101, release("Solo Works", "Anaïs Ferrand", &pcms(3, 2), false, Some("2018-02"), (48000, 16)));
    rel(&k.a, 102, release("Twice Signed", "Duo", &pcms(4, 2), false, Some("2005"), (48000, 16)));
    rel(&k.c, 103, release("Twice Signed (C)", "Duo", &pcms(4, 2), false, Some("2005"), (48000, 16)));
    rel(&k.b, 104, release("Night Bus", "Simon & Garfunkel", &pcms(5, 2), true, Some("1970"), (44100, 16)));
    rel(&k.c, 105, release("Unknown Shores", "Null & Void", &pcms(6, 2), false, None, (48000, 16)));
    let mut va = release("Various Hits", "Various Artists", &[pcm(7, 0), pcm(1, 0)], false, Some("2020"), (48000, 16));
    va.discs[0].tracks[0].artist = Some("Harbor Kid".into());
    va.discs[0].tracks[1].artist = Some("Lumen Drift".into());
    rel(&k.a, 106, va);
    rel(&k.x, 107, release("Blocked Album", "Spam", &pcms(8, 2), false, Some("2022"), (48000, 16)));

    // Library folders: one shared, one not.
    let shared = node.store.add_root(&dir.join("shared"), true).unwrap();
    let private = node.store.add_root(&dir.join("private"), false).unwrap();
    for (i, p) in pcms(1, 3).into_iter().enumerate() {
        put(node, shared, &format!("Lumen Drift - Morning Tide/{:02}.flac", i + 1), p, PcmFormat::CD);
    }
    for (i, p) in pcms(5, 2).into_iter().enumerate() {
        put(node, shared, &format!("Night Bus/{:02}.flac", i + 1), p, PcmFormat::CD);
    }
    let hires = PcmFormat { rate: 96000, bits: 24, channels: 2 };
    for (i, p) in pcms(2, 4).into_iter().enumerate() {
        put(node, private, &format!("Harbor Lights/{:02}.flac", i + 1), p, hires);
    }
    for (i, p) in pcms(9, 2).into_iter().enumerate() {
        put(node, private, &format!("Folder Artist - Folder Album/{:02} Song.flac", i + 1), p, PcmFormat::CD);
    }
    k
}

#[test]
fn browse_classes_filters_sorts_and_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let node = node_in(tmp.path());
    let k = library(&node, tmp.path());

    // Every release but the blocked key's, each with its class.
    let v = browse(&node, "kind=releases&limit=500");
    assert_eq!(v["total"], 8, "{v}");
    let class: BTreeMap<String, String> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["title"].as_str().unwrap().to_owned(), r["class"].as_str().unwrap().to_owned()))
        .collect();
    let want: BTreeMap<String, String> = [
        ("Morning Tide", "own"),
        ("Harbor Lights", "unshared"),
        ("Solo Works", "net"),
        ("Twice Signed", "net"),
        ("Night Bus", "shared"),
        ("Unknown Shores", "net"),
        // One of its tracks is Morning Tide's, in the shared folder: not "net" (no track here).
        ("Various Hits", "shared"),
        ("Folder Album", "local"),
    ]
    .into_iter()
    .map(|(a, b)| (a.to_owned(), b.to_owned()))
    .collect();
    assert_eq!(class, want);
    // Default order without text: artist, then title.
    assert_eq!(
        titles(&v["items"]),
        [
            "Solo Works",
            "Twice Signed",
            "Folder Album",
            "Harbor Lights",
            "Morning Tide",
            "Unknown Shores",
            "Night Bus",
            "Various Hits"
        ]
    );
    // Rows: the record `get` uses (A's, followed, over C's), its signer as a user row, counts and sizes.
    let twice = v["items"].as_array().unwrap().iter().find(|r| r["title"] == "Twice Signed").unwrap().clone();
    assert_eq!(twice["records"], 2);
    assert_eq!(twice["signer"]["key"], key_text(&k.a.key()));
    assert_eq!(
        (twice["signer"]["name"].as_str(), twice["signer"]["class"].as_str()),
        (Some("Alice Archive"), Some("followed"))
    );
    let harbor = v["items"].as_array().unwrap().iter().find(|r| r["title"] == "Harbor Lights").unwrap().clone();
    assert_eq!(
        (harbor["bits"].as_u64(), harbor["rate"].as_u64(), harbor["format"].as_str()),
        (Some(24), Some(96000), Some("24/96"))
    );
    assert_eq!(
        (harbor["tracks"].as_u64(), harbor["held_tracks"].as_u64(), harbor["year"].as_i64()),
        (Some(4), Some(4), Some(2021))
    );
    assert!(harbor["path"].as_str().unwrap().ends_with("Harbor Lights"), "{harbor}");
    let local = v["items"].as_array().unwrap().iter().find(|r| r["class"] == "local").unwrap().clone();
    assert!(local["id"].as_str().unwrap().starts_with("local-"));
    assert_eq!(
        (local["artist"].as_str(), local["signer"].clone(), local["tracks"].as_u64()),
        (Some("Folder Artist"), Value::Null, Some(2))
    );
    assert_eq!(local["size"], 40_000_000);

    // Classes, kinds, formats and years.
    assert_eq!(titles(&browse(&node, "kind=releases&show=local")["items"]), ["Folder Album"]);
    assert_eq!(
        titles(&browse(&node, "kind=releases&show=own,shared")["items"]),
        ["Morning Tide", "Night Bus", "Various Hits"]
    );
    assert_eq!(
        titles(&browse(&node, "kind=releases&type=cd&show=net,shared,unshared,own")["items"]),
        ["Morning Tide", "Night Bus"]
    );
    let hi = browse(&node, "kind=releases&format=24/96");
    assert_eq!(titles(&hi["items"]), ["Harbor Lights"]);
    assert_eq!(hi["formats"], json!(["16/44.1", "16/48", "24/96"]), "the formats ignore the format filter");
    assert_eq!(browse(&node, "kind=releases&type=cd")["formats"], json!(["16/44.1"]));
    assert_eq!(
        titles(&browse(&node, "kind=releases&from=2019&to=2021")["items"]),
        ["Harbor Lights", "Morning Tide", "Various Hits"]
    );
    assert_eq!(titles(&browse(&node, "kind=releases&to=1999")["items"]), ["Night Bus"]);

    // Sorts: dates oldest first and undated last either way; titles; lengths.
    let by_date = titles(&browse(&node, "kind=releases&sort=date")["items"]);
    assert_eq!(by_date.first().map(String::as_str), Some("Night Bus"));
    assert_eq!(by_date[by_date.len() - 2..], ["Folder Album", "Unknown Shores"]);
    let desc = titles(&browse(&node, "kind=releases&sort=date&desc=true")["items"]);
    assert_eq!(desc[..2], ["Harbor Lights", "Various Hits"]);
    assert_eq!(desc[desc.len() - 2..], ["Unknown Shores", "Folder Album"]);
    assert_eq!(
        titles(&browse(&node, "kind=releases&sort=title")["items"]),
        [
            "Folder Album",
            "Harbor Lights",
            "Morning Tide",
            "Night Bus",
            "Solo Works",
            "Twice Signed",
            "Unknown Shores",
            "Various Hits"
        ]
    );
    assert_eq!(titles(&browse(&node, "kind=releases&sort=length&desc=1&limit=1")["items"]), ["Harbor Lights"]);

    // Pages.
    let p1 = browse(&node, "kind=releases&limit=3");
    assert_eq!(
        (p1["items"].as_array().unwrap().len(), p1["next"].as_u64(), p1["total"].as_u64()),
        (3, Some(3), Some(8))
    );
    let p3 = browse(&node, "kind=releases&offset=6&limit=3");
    assert_eq!((p3["items"].as_array().unwrap().len(), p3["next"].clone()), (2, Value::Null));
    assert_eq!(titles(&p3["items"]), ["Night Bus", "Various Hits"]);

    // By key and by artist.
    let by_a = browse(&node, &format!("kind=releases&by={}", key_text(&k.a.key())));
    assert_eq!(titles(&by_a["items"]), ["Solo Works", "Twice Signed", "Harbor Lights", "Various Hits"]);
    let by_c = browse(&node, &format!("kind=releases&by={}", key_text(&k.c.key())));
    assert_eq!(titles(&by_c["items"]), ["Twice Signed", "Unknown Shores"], "any record of the version counts");
    assert_eq!(titles(&browse(&node, "kind=releases&artist=anaïs ferrand")["items"]), ["Solo Works", "Harbor Lights"]);
    assert_eq!(titles(&browse(&node, "kind=releases&artist=Lumen Drift")["items"]), ["Morning Tide", "Various Hits"]);
    assert_eq!(browse(&node, "kind=releases&artist=Nobody")["total"], 0);
    let lumen_tracks = browse(&node, "kind=tracks&artist=Lumen Drift&sort=release");
    assert_eq!(lumen_tracks["total"], 4, "{lumen_tracks}");

    // Tracks: sorts, the release's class and the release they are on.
    let t = browse(&node, "kind=tracks&sort=title&limit=500");
    assert_eq!(t["total"], 19);
    let first = &t["items"][0];
    assert_eq!((first["title"].as_str(), first["class"].as_str()), (Some("01 Song"), Some("local")));
    let solo = browse(&node, "kind=tracks&q=solo works 2");
    assert_eq!(solo["items"][0]["title"], "Solo Works 2");
    assert_eq!(solo["items"][0]["release"]["title"], "Solo Works");
    assert_eq!(solo["items"][0]["artist"], "Anaïs Ferrand", "the release's artist when the track has none");
    assert_eq!(solo["items"][0]["held"], false);
    let feat = browse(&node, "kind=tracks&q=søren");
    assert_eq!(titles(&feat["items"]), ["Morning Tide 2"]);
    assert_eq!(feat["items"][0]["artist"], "Lumen Drift feat. Søren Lykke");
    let by_date = browse(&node, "kind=tracks&sort=date&limit=2");
    assert_eq!(titles(&by_date["items"]), ["Night Bus 1", "Night Bus 2"]);

    // Artists: credits split; placeholders name no one; appears counts releases credited on tracks only.
    let a = browse(&node, "kind=artists&limit=500");
    let mut got = names(&a["items"]);
    got.sort();
    assert_eq!(
        got,
        [
            "Anaïs Ferrand",
            "Duo",
            "Folder Artist",
            "Harbor Kid",
            "Kōzō Arai",
            "Lumen Drift",
            "Null & Void",
            "Simon & Garfunkel",
            "Søren Lykke"
        ]
    );
    let row = |name: &str| a["items"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    let lumen = row("Lumen Drift");
    assert_eq!(
        (lumen["releases"].as_u64(), lumen["appears"].as_u64(), lumen["tracks"].as_u64()),
        (Some(1), Some(1), Some(4))
    );
    assert_eq!(lumen["year"], 2020);
    let soren = row("Søren Lykke");
    assert_eq!(
        (soren["releases"].as_u64(), soren["appears"].as_u64(), soren["tracks"].as_u64()),
        (Some(0), Some(1), Some(1))
    );
    assert_eq!(row("Anaïs Ferrand")["releases"], 2);
    // Newest first by date.
    assert_eq!(names(&browse(&node, "kind=artists&sort=date&limit=1")["items"]), ["Anaïs Ferrand"]);
    assert_eq!(names(&browse(&node, "kind=artists&show=local")["items"]), ["Folder Artist"]);

    // Users: own, followed and trusted by default; blocked and the others when asked.
    let users = |q: &str| -> Vec<(String, String)> {
        browse(&node, q)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| (u["key"].as_str().unwrap().to_owned(), u["class"].as_str().unwrap().to_owned()))
            .collect()
    };
    let me = node.identity_text();
    let mut u = users("kind=users");
    u.sort();
    let mut want = vec![
        (me.clone(), "own".to_owned()),
        (key_text(&k.a.key()), "followed".to_owned()),
        (key_text(&k.b.key()), "trusted".to_owned()),
    ];
    want.sort();
    assert_eq!(u, want);
    assert_eq!(users("kind=users&class=blocked"), [(key_text(&k.x.key()), "blocked".to_owned())]);
    assert_eq!(users("kind=users&class=other"), [(key_text(&k.c.key()), "other".to_owned())]);
    assert_eq!(users("kind=users&show=net,local,shared,unshared,own,trusted,blocked").len(), 4);
    assert_eq!(users("kind=users&show=net,local,shared,unshared,own,blocked").len(), 3, "trusted left out");
    let alice = browse(&node, "kind=users&q=alice");
    assert_eq!(alice["items"][0]["name"], "Alice Archive");
    assert_eq!(alice["items"][0]["records"], 4);
    assert_eq!(alice["items"][0]["priority"], 1, "0 is the node's main identity");

    // Everything at once, with the best hits.
    let all = browse(&node, "q=harbor");
    let best: Vec<(String, String)> = all["best"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (b["kind"].as_str().unwrap().to_owned(), b["name"].as_str().or(b["title"].as_str()).unwrap().to_owned())
        })
        .collect();
    assert_eq!(
        best[..2],
        [("artist".to_owned(), "Harbor Kid".to_owned()), ("release".to_owned(), "Harbor Lights".to_owned())]
    );
    assert!(best.len() <= 6);
    assert_eq!(titles(&all["releases"]["items"]), ["Harbor Lights"]);
    assert_eq!(all["tracks"]["total"], 5, "four of Harbor Lights and Harbor Kid's: {}", all["tracks"]);
    assert_eq!(all["users"]["total"], 0);
    assert_eq!(names(&all["artists"]["items"]), ["Harbor Kid"]);
    assert!(browse(&node, "")["best"].as_array().unwrap().is_empty(), "best hits only with text");
    assert_eq!(browse(&node, "")["releases"]["total"], 8);

    // Refusals.
    assert!(browse_err(&node, "kind=albums").contains("kind"));
    assert!(browse_err(&node, "sort=year").contains("sort"));
    assert!(browse_err(&node, "kind=releases&show=mine").contains("show"));
    assert!(browse_err(&node, "kind=releases&from=last").contains("from"));
    assert!(browse_err(&node, "kind=releases&by=nobody").contains("nobody"));
    assert!(browse_err(&node, "desc=maybe").contains("desc"));
}

#[test]
fn catalog_version_follows_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let node = node_in(tmp.path());
    let v0 = catalog::version(&node).unwrap();
    assert_eq!(v0.len(), 16);
    // Nothing changed: the same text, also once the catalog is built.
    browse(&node, "kind=releases");
    assert_eq!(catalog::version(&node).unwrap(), v0);
    // A record of the node's own.
    node.publish(EntryBody::Release(Box::new(release("Own", "Me", &pcms(30, 2), false, None, (44100, 16))))).unwrap();
    let v1 = catalog::version(&node).unwrap();
    assert_ne!(v1, v0);
    // A key followed, then its profile.
    let a = TestIdentity::new(31);
    submit(&node, &a.device_entry(T0));
    node.store.follow(&a.key()).unwrap();
    let v2 = catalog::version(&node).unwrap();
    assert_ne!(v2, v1);
    submit(&node, &a.sign(T0 + 1, EntryBody::Profile(Profile { name: "A".into(), about: None, avatar: None })));
    let v3 = catalog::version(&node).unwrap();
    assert_ne!(v3, v2);
    // A file in a library folder.
    let root = node.store.add_root(&tmp.path().join("music"), true).unwrap();
    put(&node, root, "A - B/01.flac", pcm(32, 0), PcmFormat::CD);
    let v4 = catalog::version(&node).unwrap();
    assert_ne!(v4, v3);
    assert_eq!(catalog::version(&node).unwrap(), v4);
}

#[test]
fn retracted_and_superseded_records() {
    let tmp = tempfile::tempdir().unwrap();
    let node = node_in(tmp.path());
    let a = TestIdentity::new(21);
    submit(&node, &a.device_entry(T0));
    node.store.follow(&a.key()).unwrap();
    let sign = |ts: u64, body: EntryBody| {
        let e = a.sign(T0 + ts, body);
        submit(&node, &e);
        id_of(&e)
    };
    let rel = |title: &str, n: u16, supersedes| {
        let mut r = release(title, "A", &pcms(n, 2), false, None, (44100, 16));
        r.supersedes = supersedes;
        EntryBody::Release(Box::new(r))
    };
    // Retracted; superseded; superseded by a record taken back since (the older one shows again).
    let draft = sign(10, rel("Old Draft", 10, None));
    sign(11, EntryBody::Retract(Retract { entry: draft }));
    let first = sign(12, rel("First Take", 11, None));
    sign(13, rel("Second Take", 12, Some(first)));
    let kept = sign(14, rel("Kept Title", 13, None));
    let withdrawn = sign(15, rel("Withdrawn", 14, Some(kept)));
    sign(16, EntryBody::Retract(Retract { entry: withdrawn }));
    assert_eq!(titles(&browse(&node, "kind=releases")["items"]), ["Kept Title", "Second Take"]);
}

/// `show` without `trusted` leaves out what trusted keys alone bring (SPEC §10, Library browsing): their releases
/// that no followed key signed and that are not here, the tracks and artists of those, and the trusted users.
#[test]
fn browse_without_trusted() {
    let tmp = tempfile::tempdir().unwrap();
    let node = node_in(tmp.path());
    // A followed; B trusted by the node; D trusted through A; C unknown.
    let (a, b, c, d) = (TestIdentity::new(41), TestIdentity::new(42), TestIdentity::new(43), TestIdentity::new(44));
    for (i, id) in [&a, &b, &c, &d].into_iter().enumerate() {
        submit(&node, &id.device_entry(T0 + i as u64));
    }
    node.store.follow(&a.key()).unwrap();
    actions::register(&node, "trust", &key_text(&b.key()), None, None).unwrap();
    submit(&node, &a.sign(T0 + 10, EntryBody::Trust(Trust { key: d.key(), note: None })));
    let sign = |id: &TestIdentity, ts: u64, r: &Release| {
        submit(&node, &id.sign(T0 + ts, EntryBody::Release(Box::new(r.clone()))))
    };
    let rel = |title: &str, artist: &str, n: u16| release(title, artist, &pcms(n, 2), false, Some("2010"), (48000, 16));
    sign(&a, 100, &rel("Followed Album", "Alpha Band", 51));
    // B's alone, in a format no other release has, a track crediting A's artist too.
    let mut only = release("Trusted Only", "Beta Solo", &pcms(52, 2), false, Some("2011"), (192000, 24));
    only.discs[0].tracks[1].artist = Some("Beta Solo feat. Alpha Band".into());
    sign(&b, 101, &only);
    // B's, and A's record of the same version.
    let pick = rel("Shared Pick", "Gamma Trio", 53);
    sign(&b, 102, &pick);
    sign(&a, 103, &pick);
    sign(&d, 104, &rel("Through Ada", "Delta Duo", 54));
    // B's with its tracks here.
    sign(&b, 105, &rel("On Disk", "Epsilon", 55));
    let root = node.store.add_root(&tmp.path().join("music"), false).unwrap();
    for (i, p) in pcms(55, 2).into_iter().enumerate() {
        put(&node, root, &format!("On Disk/{:02}.flac", i + 1), p, PcmFormat { rate: 48000, bits: 16, channels: 2 });
    }
    // B's and the unknown C's; C's alone; the node's own.
    let stranger = rel("With Stranger", "Zeta", 56);
    sign(&b, 106, &stranger);
    sign(&c, 107, &stranger);
    sign(&c, 108, &rel("Stranger Shores", "Eta", 57));
    node.publish(EntryBody::Release(Box::new(rel("Mine", "Theta", 58)))).unwrap();

    let mut all = titles(&browse(&node, "kind=releases&limit=500")["items"]);
    all.sort();
    let want_all = [
        "Followed Album",
        "Mine",
        "On Disk",
        "Shared Pick",
        "Stranger Shores",
        "Through Ada",
        "Trusted Only",
        "With Stranger",
    ];
    assert_eq!(all, want_all);
    for q in ["show=trusted", "show=net,local,shared,unshared,own,trusted"] {
        assert_eq!(browse(&node, &format!("kind=releases&{q}"))["total"], 8, "{q}");
    }
    const OFF: &str = "show=net,local,shared,unshared,own";
    let v = browse(&node, &format!("kind=releases&limit=500&{OFF}"));
    let mut kept = titles(&v["items"]);
    kept.sort();
    assert_eq!(kept, ["Followed Album", "Mine", "On Disk", "Shared Pick", "Stranger Shores"], "{v}");
    let row = |title: &str| v["items"].as_array().unwrap().iter().find(|r| r["title"] == title).unwrap().clone();
    let pick_row = row("Shared Pick");
    assert_eq!((pick_row["records"].as_u64(), pick_row["class"].as_str()), (Some(2), Some("net")));
    assert_eq!(pick_row["signer"]["key"], key_text(&a.key()), "the followed key's record is the one shown");
    assert_eq!(row("On Disk")["class"], "unshared");
    assert_eq!(v["formats"], json!(["16/48"]), "the formats of the releases kept");
    assert_eq!(browse(&node, "kind=releases")["formats"], json!(["16/48", "24/192"]));
    // With the classes: `net` alone, then with `trusted`.
    let mut net = titles(&browse(&node, "kind=releases&show=net")["items"]);
    net.sort();
    assert_eq!(net, ["Followed Album", "Shared Pick", "Stranger Shores"]);
    assert_eq!(browse(&node, "kind=releases&show=net,trusted")["total"], 6);

    // Tracks follow their release.
    assert_eq!(browse(&node, "kind=tracks&limit=500")["total"], 16);
    let t = browse(&node, &format!("kind=tracks&limit=500&{OFF}"));
    assert_eq!(t["total"], 10, "{t}");
    let on: BTreeSet<String> =
        t["items"].as_array().unwrap().iter().map(|x| x["release"]["title"].as_str().unwrap().to_owned()).collect();
    assert_eq!(on.into_iter().collect::<Vec<_>>(), kept);

    // Artists: those only the releases left out credit go; one credited elsewhere too stays.
    let artists = |q: &str| {
        let mut n = names(&browse(&node, &format!("kind=artists&limit=500{q}"))["items"]);
        n.sort();
        n
    };
    assert_eq!(artists(""), ["Alpha Band", "Beta Solo", "Delta Duo", "Epsilon", "Eta", "Gamma Trio", "Theta", "Zeta"]);
    assert_eq!(artists(&format!("&{OFF}")), ["Alpha Band", "Epsilon", "Eta", "Gamma Trio", "Theta"]);

    // Users: the trusted keys go (B, and D through A), unless asked for by class.
    let users = |q: &str| -> Vec<String> {
        let mut u: Vec<String> = browse(&node, &format!("kind=users{q}"))["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["key"].as_str().unwrap().to_owned())
            .collect();
        u.sort();
        u
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let me = node.identity_text();
    assert_eq!(users(""), sorted(vec![me.clone(), key_text(&a.key()), key_text(&b.key()), key_text(&d.key())]));
    assert_eq!(users(&format!("&{OFF}")), sorted(vec![me.clone(), key_text(&a.key())]));
    assert_eq!(users(&format!("&{OFF}&class=trusted")), sorted(vec![key_text(&b.key()), key_text(&d.key())]));

    // Everything at once: no best hit, release, track or artist of B's alone.
    let beta = browse(&node, &format!("q=beta solo&{OFF}"));
    assert!(beta["best"].as_array().unwrap().is_empty(), "{beta}");
    for part in ["releases", "tracks", "artists", "users"] {
        assert_eq!(beta[part]["total"], 0, "{part}: {beta}");
    }
    assert_eq!(browse(&node, "q=beta solo")["releases"]["total"], 1);

    // Followed, B brings its releases again; D is still trusted only.
    node.store.follow(&b.key()).unwrap();
    let mut kept = titles(&browse(&node, &format!("kind=releases&limit=500&{OFF}"))["items"]);
    kept.sort();
    assert_eq!(
        kept,
        ["Followed Album", "Mine", "On Disk", "Shared Pick", "Stranger Shores", "Trusted Only", "With Stranger"]
    );
    assert_eq!(users(&format!("&{OFF}")), sorted(vec![me, key_text(&a.key()), key_text(&b.key())]));
}

#[test]
fn release_artist_and_key_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let node = node_in(tmp.path());
    let k = library(&node, tmp.path());
    let row = |title: &str| {
        browse(&node, "kind=releases&limit=500")["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["title"] == title)
            .unwrap()
            .clone()
    };

    // A followed key suggests a title for the own release; the user comments on it.
    let tide = row("Morning Tide");
    let version = tide["version"].as_str().unwrap().to_owned();
    let vid = szn_model::VersionId(hex::decode(&version).unwrap().try_into().unwrap());
    let fix = Note {
        target: NoteTarget::Version(vid),
        kind: NoteKind::Metadata,
        text: None,
        fields: Some(BTreeMap::from([("ALBUM".to_owned(), "Morning Tide (Remaster)".to_owned())])),
        other: None,
    };
    submit(&node, &k.a.sign(T0 + 200, EntryBody::Note(fix)));
    actions::note(
        &node,
        &actions::NoteRequest {
            target: version.clone(),
            kind: "comment".into(),
            text: Some("Lovely".into()),
            fields: BTreeMap::new(),
            other: None,
            as_: None,
            group: None,
        },
    )
    .unwrap();
    let c = catalog::get(&node).unwrap();
    let page = |id: &str, record: Option<String>| {
        pages::release(&node, &c, id, &pages::ReleaseQuery { record, as_: None }, None).unwrap()
    };

    let p = page(&version, None);
    assert_eq!(
        (p["title"].as_str(), p["class"].as_str(), p["kind"].as_str()),
        (Some("Morning Tide"), Some("own"), Some("cd"))
    );
    assert_eq!(p["credits"], json!(["Lumen Drift"]));
    assert_eq!(
        (p["can_edit"].clone(), p["can_sign"].clone(), p["job"].clone()),
        (json!(true), json!(false), Value::Null)
    );
    assert_eq!(p["folder"]["shared"], true);
    assert!(p["folder"]["path"].as_str().unwrap().ends_with("Lumen Drift - Morning Tide"));
    let tracks = p["discs"][0]["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 3);
    assert_eq!(
        (tracks[1]["title"].as_str(), tracks[1]["artist"].as_str()),
        (Some("Morning Tide 2"), Some("Lumen Drift feat. Søren Lykke"))
    );
    assert!(tracks.iter().all(|t| t["held"] == true));
    let files: Vec<(String, String)> = p["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap().to_owned(), f["role"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(
        files,
        [("01.flac".into(), "audio".into()), ("02.flac".into(), "audio".into()), ("03.flac".into(), "audio".into())]
    );
    assert_eq!(p["versions"].as_array().unwrap().len(), 1);
    assert_eq!(p["versions"][0]["current"], true);
    // A version row carries its record's signing time and log facts, as the page does.
    assert_eq!(
        (p["versions"][0]["signed_ms"].clone(), p["versions"][0]["log"].clone()),
        (p["signed_ms"].clone(), p["log"].clone())
    );
    assert_eq!(titles(&p["also_on"]), ["Various Hits"]);
    assert_eq!(p["more_by"], json!([]));
    assert!(p["signed_ms"].as_u64().unwrap() > T0);
    assert_eq!(p["log"], Value::Null);
    let corr = p["corrections"].as_array().unwrap();
    assert_eq!(corr.len(), 1, "{}", p["corrections"]);
    assert_eq!(
        (corr[0]["field"].as_str(), corr[0]["current"].as_str(), corr[0]["suggested"].as_str()),
        (Some("ALBUM"), Some("Morning Tide"), Some("Morning Tide (Remaster)"))
    );
    assert_eq!(corr[0]["by"]["key"], key_text(&k.a.key()));
    assert_eq!(corr[0]["track"], Value::Null);
    let notes = p["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2, "{}", p["notes"]);
    let retractable: BTreeMap<String, bool> =
        notes.iter().map(|n| (n["kind"].as_str().unwrap().to_owned(), n["retractable"].as_bool().unwrap())).collect();
    assert_eq!(retractable, BTreeMap::from([("comment".to_owned(), true), ("metadata".to_owned(), false)]));
    // The same page by the record's ID, a prefix of the version, or a track.
    assert_eq!(page(tide["record"].as_str().unwrap(), None)["id"], version);
    assert_eq!(page(&version[..12], None)["id"], version);

    // Another record of the version: its own title and signer.
    let twice = row("Twice Signed");
    let tv = twice["version"].as_str().unwrap();
    let c_rec = c_record(&node, &k.c.key(), tv);
    let p = page(tv, Some(c_rec.clone()));
    assert_eq!((p["title"].as_str(), p["record"].as_str()), (Some("Twice Signed (C)"), Some(c_rec.as_str())));
    assert_eq!(p["signer"]["key"], key_text(&k.c.key()));
    assert_eq!(p["signer"]["class"], "other");
    assert_eq!(p["can_edit"], false);
    let other = row("Harbor Lights")["record"].as_str().unwrap().to_owned();
    let err = pages::release(&node, &c, tv, &pages::ReleaseQuery { record: Some(other), as_: None }, None).unwrap_err();
    assert!(format!("{err:#}").contains("another version"), "{err:#}");
    let p = page(tv, None);
    assert_eq!((p["title"].as_str(), p["records"].as_u64()), (Some("Twice Signed"), Some(2)));
    assert_eq!(p["store"], json!({ "store": "Store", "url": null, "as_downloaded": false }));
    assert_eq!(p["discs"][0]["tracks"][0]["held"], false);

    // Credits split, more by the first one.
    let p = page(row("Harbor Lights")["id"].as_str().unwrap(), None);
    assert_eq!(p["credits"], json!(["Kōzō Arai", "Anaïs Ferrand"]));
    assert_eq!(titles(&p["more_by"]), Vec::<String>::new());
    let p = page(row("Solo Works")["id"].as_str().unwrap(), None);
    assert_eq!(titles(&p["more_by"]), ["Harbor Lights"]);

    // A folder no one signed.
    let local = row("Folder Album");
    let p = page(local["id"].as_str().unwrap(), None);
    assert_eq!(
        (p["can_sign"].clone(), p["can_edit"].clone(), p["class"].clone()),
        (json!(true), json!(false), json!("local"))
    );
    assert_eq!(p["folder"]["shared"], false);
    assert_eq!(p["discs"][0]["tracks"].as_array().unwrap().len(), 2);
    assert_eq!(titles(&p["discs"][0]["tracks"]), ["01 Song", "02 Song"]);
    assert_eq!(p["files"][0]["role"], "audio");
    assert_eq!(p["versions"], json!([]));
    assert!(pages::release(&node, &c, "local-0000", &pages::ReleaseQuery::default(), None).is_err());

    // The artist page.
    let a =
        pages::artist(&node, &c, &pages::ArtistQuery { name: "lumen drift".into(), offset: 0, limit: None, as_: None })
            .unwrap();
    assert_eq!(a["name"], "Lumen Drift");
    assert_eq!(titles(&a["releases"]), ["Morning Tide"]);
    assert_eq!(titles(&a["appears"]), ["Various Hits"]);
    assert_eq!(a["tracks"]["total"], 4);
    assert_eq!(titles(&a["tracks"]["items"]), ["Various Hits 2", "Morning Tide 1", "Morning Tide 2", "Morning Tide 3"]);
    let a = pages::artist(
        &node,
        &c,
        &pages::ArtistQuery { name: "Lumen Drift".into(), offset: 1, limit: Some(2), as_: None },
    )
    .unwrap();
    assert_eq!((a["tracks"]["items"].as_array().unwrap().len(), a["tracks"]["next"].as_u64()), (2, Some(3)));
    assert!(
        pages::artist(&node, &c, &pages::ArtistQuery { name: "Various Artists".into(), ..Default::default() }).is_err()
    );

    // Key pages list user rows.
    let kb = actions::key_info(&node, &key_text(&k.b.key()), None).unwrap();
    let by: Vec<(String, String)> = kb["trusted_by"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| (u["key"].as_str().unwrap().to_owned(), u["class"].as_str().unwrap().to_owned()))
        .collect();
    assert!(by.contains(&(key_text(&k.a.key()), "followed".into())), "{kb}");
    assert!(by.contains(&(node.identity_text(), "own".into())), "{kb}");
    let ka = actions::key_info(&node, &key_text(&k.a.key()), None).unwrap();
    let t0 = &ka["trusts"][0];
    assert_eq!(
        (t0["name"].as_str(), t0["class"].as_str(), t0["records"].as_u64()),
        (Some("Bea"), Some("trusted"), Some(1))
    );
    assert!(t0["fp"].is_string() && t0.get("avatar").is_some() && t0.get("priority").is_some(), "{t0}");
    assert_eq!(ka["class"], "followed", "the key's own fields stay");
}

/// The record a key signed of a version.
fn c_record(node: &Node, key: &PublicKey, version: &str) -> String {
    let v = szn_model::VersionId(hex::decode(version).unwrap().try_into().unwrap());
    for id in node.store.records_of_version(&v).unwrap() {
        if node.store.entry(&id).unwrap().unwrap().author == *key {
            return id.to_hex();
        }
    }
    panic!("no record of {version} by that key")
}

/// The routes over HTTP: answers and refusals as `{"error"}` with 400.
#[test]
fn routes() {
    let d = Daemon::start("");
    let a = TestIdentity::new(21);
    let r = release("Route Album", "Route Artist feat. Guest", &pcms(30, 2), false, Some("2024"), (48000, 16));
    let version = version_id(&r).to_hex();
    for e in [a.device_entry(T0), a.sign(T0 + 1, EntryBody::Release(Box::new(r)))] {
        assert_eq!(d.post("/api/entries", json!({ "wire": hex::encode(e.to_wire()) }))["outcome"], "Stored");
    }
    d.post("/api/follow", json!({ "key": key_text(&a.key()) }));
    let all = d.get("/api/browse?q=route");
    assert_eq!(all["releases"]["total"], 1, "{all}");
    assert_eq!(
        (all["best"][0]["kind"].as_str(), all["best"][0]["name"].as_str()),
        (Some("artist"), Some("Route Artist"))
    );
    assert_eq!(
        (all["best"][1]["kind"].as_str(), all["best"][1]["title"].as_str()),
        (Some("release"), Some("Route Album"))
    );
    assert_eq!(all["reading"], false);
    let v = d.get("/api/browse?kind=artists&q=guest");
    assert_eq!(names(&v["items"]), ["Guest"]);
    let p = d.get(&format!("/api/release/{version}"));
    assert_eq!((p["title"].as_str(), p["class"].as_str()), (Some("Route Album"), Some("net")));
    assert_eq!(p["credits"], json!(["Route Artist", "Guest"]));
    assert_eq!(p["discs"][0]["tracks"][0]["credits"], json!(["Route Artist", "Guest"]));
    assert_eq!(p["job"], Value::Null);
    // Rows carry the names `GET /api/artist` takes.
    assert_eq!(all["releases"]["items"][0]["credits"], json!(["Route Artist", "Guest"]));
    let t = d.get("/api/browse?kind=tracks");
    assert_eq!(t["items"][0]["credits"], json!(["Route Artist", "Guest"]));
    let artist = d.get("/api/artist?name=Route%20Artist");
    assert_eq!(titles(&artist["releases"]), ["Route Album"]);
    let k = d.get(&format!("/api/key/{}", key_text(&a.key())));
    assert_eq!((k["class"].as_str(), k["records"].as_u64()), (Some("followed"), Some(1)));
    assert!(d.get_refused("/api/browse?kind=albums", 400).contains("kind"));
    assert!(d.get_refused("/api/browse?nope=1", 400).contains("nope"));
    assert!(d.get_refused("/api/release/0123456789abcdef", 400).contains("0123456789abcdef"));
    assert!(d.get_refused("/api/artist?name=Nobody", 400).contains("Nobody"));
    // The release list still answers.
    assert_eq!(d.get("/api/releases")["releases"].as_array().map(Vec::len), Some(1));
}

/// Times the routes on a big synthetic store: `SZN_BROWSE_RELEASES` releases (default 5000) of 12 tracks by 60
/// keys, each with its tags snapshot (one in ten listing its artists), a third of them in library folders, and 300
/// folders no one signed; the store goes in `SZN_BROWSE_DIR` (default: the system temp dir).
#[test]
#[ignore]
fn browse_speed() {
    let n: usize = std::env::var("SZN_BROWSE_RELEASES").ok().and_then(|s| s.parse().ok()).unwrap_or(5000);
    let tmp = match std::env::var_os("SZN_BROWSE_DIR") {
        Some(d) => tempfile::tempdir_in(d).unwrap(),
        None => tempfile::tempdir().unwrap(),
    };
    let node = node_in(tmp.path());
    let t = Instant::now();
    let ids: Vec<TestIdentity> = (0..60).map(|i| TestIdentity::new(100 + i)).collect();
    for (i, id) in ids.iter().enumerate() {
        submit(&node, &id.device_entry(T0 + i as u64));
        submit(
            &node,
            &id.sign(T0 + 100, EntryBody::Profile(Profile { name: format!("User {i}"), about: None, avatar: None })),
        );
        if i < 20 {
            node.store.follow(&id.key()).unwrap();
        }
    }
    let words =
        ["Harbor", "Night", "Light", "Tide", "River", "Glass", "Echo", "Velvet", "Static", "Paper", "Moon", "Ash"];
    let artists: Vec<String> = (0..800).map(|i| format!("{} {} {i}", words[i % 12], words[(i / 12) % 12])).collect();
    let shared = node.store.add_root(&tmp.path().join("shared"), true).unwrap();
    let private = node.store.add_root(&tmp.path().join("private"), false).unwrap();
    let mut tracks = 0;
    let mut snapshots = Vec::new();
    for i in 0..n {
        let artist = if i % 10 == 0 {
            format!("{} & {}", artists[i % 800], artists[(i * 7) % 800])
        } else if i % 17 == 0 {
            "Various Artists".to_owned()
        } else {
            artists[i % 800].clone()
        };
        let ids_i = pcms(1000 + i as u16, 12);
        tracks += ids_i.len();
        let date = format!("{}-{:02}", 1960 + (i % 64), 1 + i % 12);
        let title = format!("{} {} {}", words[(i * 5) % 12], words[(i * 3) % 12], i);
        let mut r = release(
            &title,
            &artist,
            &ids_i,
            i % 3 == 0,
            Some(&date),
            if i % 4 == 0 { (96000, 24) } else { (44100, 16) },
        );
        for (k, t) in r.discs[0].tracks.iter_mut().enumerate() {
            if i % 17 == 0 || k == 3 {
                t.artist = Some(format!("{} feat. {}", artists[(i + k) % 800], artists[(i + k + 1) % 800]));
            }
        }
        // Its tags snapshot, as records carry; those of "A & B" credits list A and B (`ALBUMARTISTS`).
        let listed = [artists[i % 800].as_str(), artists[(i * 7) % 800].as_str()];
        let snapshot = tags_snapshot(&r, if i % 10 == 0 { &listed } else { &[] });
        let blob = node.store.put(&snapshot).unwrap();
        snapshots.push(blob);
        r.files.push(ReleaseFile { path: None, role: FileRole::Tags, disc: None, blob, size: snapshot.len() as u64 });
        submit(&node, &ids[i % 60].sign(T0 + 1000 + i as u64, EntryBody::Release(Box::new(r))));
        if i % 3 == 1 {
            let root = if i % 2 == 0 { shared } else { private };
            for (k, p) in ids_i.into_iter().enumerate() {
                put(&node, root, &format!("{artist} - {title}/{:02}.flac", k + 1), p, PcmFormat::CD);
            }
        }
    }
    for i in 0..300 {
        for k in 0..10 {
            put(&node, private, &format!("Unsigned {i}/{:02} Track.flac", k + 1), pcm(60_000 + i, k), PcmFormat::CD);
        }
    }
    let size = std::fs::metadata(Paths::new(tmp.path().join("data")).store()).map(|m| m.len()).unwrap_or(0);
    eprintln!(
        "store: {n} releases, {tracks} tracks, {} library files, {:.1} MB, made in {:.1} s",
        n / 3 * 12 + 3000,
        size as f64 / 1e6,
        t.elapsed().as_secs_f64()
    );

    let time = |what: &str, f: &dyn Fn() -> Value| {
        let t = Instant::now();
        let v = f();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let t2 = Instant::now();
        f();
        eprintln!("{what:<44} {ms:8.1} ms   again {:8.1} ms", t2.elapsed().as_secs_f64() * 1000.0);
        v
    };
    let t = Instant::now();
    let c = catalog::get(&node).unwrap();
    eprintln!(
        "{:<44} {:8.1} ms (reading tags: {})",
        "catalog build (cold)",
        t.elapsed().as_secs_f64() * 1000.0,
        browse(&node, "kind=users")["reading"]
    );
    // Wait for the background tag reading, then build again.
    let t = Instant::now();
    while browse(&node, "kind=users&limit=1")["reading"] == true && t.elapsed().as_secs() < 120 {
        std::thread::yield_now();
    }
    eprintln!("{:<44} {:8.1} ms", "tags read (300 folders, 3000 files)", t.elapsed().as_secs_f64() * 1000.0);
    drop(c);
    let t = Instant::now();
    catalog::get(&node).unwrap();
    eprintln!("{:<44} {:8.1} ms", "catalog stamp check (warm)", t.elapsed().as_secs_f64() * 1000.0);
    // About what the cold build spent reading the snapshots (read again here, from a warm page cache).
    let t = Instant::now();
    let bytes: usize = snapshots
        .iter()
        .map(|h| {
            let b = node.store.get(h).unwrap().unwrap();
            TagsSnapshot::from_cbor(&b).unwrap();
            b.len()
        })
        .sum();
    eprintln!(
        "{:<44} {:8.1} ms",
        format!("{} tags snapshots read ({:.1} MB)", snapshots.len(), bytes as f64 / 1e6),
        t.elapsed().as_secs_f64() * 1000.0
    );

    for q in [
        "",
        "q=harbor",
        "q=night tide",
        "kind=releases",
        "kind=releases&q=harbor",
        "kind=releases&sort=date&desc=true",
        "kind=releases&sort=title",
        "kind=releases&format=24/96&type=cd&from=1990&to=2000",
        "kind=releases&show=shared,unshared",
        "kind=releases&artist=Harbor Night 1",
        "kind=releases&offset=2000&limit=500",
        "kind=tracks",
        "kind=tracks&q=echo",
        "kind=tracks&sort=length&desc=true",
        "kind=tracks&sort=release",
        "kind=artists",
        "kind=artists&q=velvet",
        "kind=artists&sort=date",
        "kind=users",
        "kind=users&q=user 1",
    ] {
        time(&format!("browse {}", if q.is_empty() { "(all)" } else { q }), &|| browse(&node, q));
    }
    let c = catalog::get(&node).unwrap();
    let first = browse(&node, "kind=releases&limit=1")["items"][0]["id"].as_str().unwrap().to_owned();
    time("release page", &|| pages::release(&node, &c, &first, &pages::ReleaseQuery::default(), None).unwrap());
    let local = browse(&node, "kind=releases&show=local&limit=1")["items"][0]["id"].as_str().unwrap().to_owned();
    time("release page (local folder)", &|| {
        pages::release(&node, &c, &local, &pages::ReleaseQuery::default(), None).unwrap()
    });
    let q = pages::ArtistQuery { name: "Harbor Night 12".into(), ..Default::default() };
    time("artist page", &|| pages::artist(&node, &c, &q).unwrap());

    // A change (a follow) makes the next answer build again.
    node.store.follow(&ids[30].key()).unwrap();
    let t = Instant::now();
    catalog::get(&node).unwrap();
    eprintln!("{:<44} {:8.1} ms", "catalog build after a follow", t.elapsed().as_secs_f64() * 1000.0);
}
