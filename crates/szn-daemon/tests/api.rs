//! The local HTTP API over real HTTP (SPEC §10 Local API, §12 Import): a daemon run in this process on a new node in
//! a temp dir, without a network, on synthetic rips of a fictional release (`szn_fixtures`). Tests that write FLAC
//! files with the `flac` tool skip with a message when it is missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeSet;
use std::path::Path;

use common::daemon::Daemon;
use common::*;
use serde_json::{Value, json};
use szn_fixtures::{Codec, Layout, Rip, RipSpec, sample_disc, write_rip};
use szn_model::conformance::TestIdentity;
use szn_model::{KeyRole, follow_link, key_to_text};

const ARTIST: &str = "Velvet Lantern Ensemble";
const ALBUM: &str = "Tidewater Glass";

/// The sample disc (an HTOA and three tracks) as a fictional release, ripped in `layout` with `codec`, with an EAC
/// log and a cue.
fn tidewater(layout: Layout, codec: Codec) -> RipSpec {
    RipSpec { artist: ARTIST.into(), album: ALBUM.into(), layout, codec, ..sample_disc() }
}

fn hexes(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_owned()).collect()
}

fn rip_hexes(r: &Rip) -> Vec<String> {
    r.tracks.iter().map(|t| t.pcm_id.unwrap().to_hex()).collect()
}

fn is_hex64(v: &Value) -> bool {
    v.as_str().is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn identity(n: u8) -> String {
    key_to_text(&TestIdentity::new(n).key(), KeyRole::Identity)
}

/// The library folder entry of `/api/library` for `path`.
fn folder(d: &Daemon, path: &Path) -> Value {
    let all = d.get("/api/library");
    all["folders"].as_array().unwrap().iter().find(|f| f["path"] == json!(path)).cloned().unwrap_or(Value::Null)
}

/// Access (SPEC §10): the token on every request (no cookie or other way in), the Host header, a JSON content type on
/// requests that change state, no web page, no CORS headers.
#[test]
fn access_checks() {
    let d = Daemon::start("api_host_names = [\"szn-box.test\"]\n");
    let port = d.addr.port();
    let bearer = d.bearer();
    let mut seen = Vec::new();
    let mut call = |method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>| {
        let r = d.raw(method, path, headers, body);
        seen.push((format!("{method} {path} {headers:?} -> {}", r.status), r.headers.clone()));
        r
    };

    // The token.
    let r = call("GET", "/api/status", &[], None);
    assert_eq!((r.status, r.json()), (401, json!({ "error": "the API token is needed" })));
    let mut wrong = d.token.clone().into_bytes();
    let last = wrong.len() - 1;
    wrong[last] = if wrong[last] == b'0' { b'1' } else { b'0' };
    let wrong = format!("Bearer {}", String::from_utf8(wrong).unwrap());
    assert_eq!(call("GET", "/api/status", &[("Authorization", &wrong)], None).status, 401);
    let short = format!("Bearer {}", &d.token[..32]);
    assert_eq!(call("GET", "/api/status", &[("Authorization", &short)], None).status, 401);
    assert_eq!(call("GET", "/api/status", &[("Authorization", &d.token)], None).status, 401, "no Bearer scheme");
    let r = call("GET", "/api/status", &[("Authorization", &bearer)], None);
    assert_eq!(r.status, 200, "{}", r.body);
    let status = r.json();
    assert_eq!(status["api"], json!(d.addr));
    assert_eq!(status["library_folders"], 1, "the download folder");
    assert_eq!(status["own_entries"], 1, "the device entry of szn init");
    assert!(status["identity"].as_str().unwrap().starts_with("szn1"));
    assert!(status.get("net").is_none(), "no network");
    // Without a network, network routes answer 503.
    assert_eq!(call("GET", "/api/peers", &[("Authorization", &bearer)], None).status, 503);

    // The Host header: checked before the token.
    for host in [format!("localhost:{port}"), format!("LOCALHOST:{port}"), format!("szn-box.test:{port}")] {
        let r = call("GET", "/api/status", &[("Host", &host), ("Authorization", &bearer)], None);
        assert_eq!(r.status, 200, "Host {host}: {}", r.body);
    }
    let misdirected = json!({ "error": "the Host header does not name this node's API" });
    for host in [
        format!("evil.example:{port}"),
        format!("127.0.0.1:{}", port.wrapping_add(1)),
        "127.0.0.1".to_owned(),
        format!("localhost.evil.example:{port}"),
        format!("szn-box.test.evil.example:{port}"),
    ] {
        let r = call("GET", "/api/status", &[("Host", &host), ("Authorization", &bearer)], None);
        assert_eq!((r.status, r.json()), (421, misdirected.clone()), "Host {host}");
        let r = call("GET", "/api/status", &[("Host", &host)], None);
        assert_eq!(r.status, 421, "Host {host} without a token");
    }
    let r = call("GET", "/api/status", &[("Host", ""), ("Authorization", &bearer)], None);
    assert_eq!(r.status, 421, "an empty Host");

    // A JSON content type on requests that change state.
    let on = r#"{"on": false}"#;
    let media = json!({ "error": "requests that change state must be JSON" });
    for ct in [None, Some("text/plain"), Some("application/x-www-form-urlencoded"), Some("multipart/form-data")] {
        let mut h = vec![("Authorization", bearer.as_str())];
        h.extend(ct.map(|c| ("Content-Type", c)));
        let r = call("POST", "/api/mirror", &h, Some(on));
        assert_eq!((r.status, r.json()), (415, media.clone()), "Content-Type {ct:?}");
    }
    let r = call("POST", "/api/shutdown", &[("Authorization", &bearer)], Some("{}"));
    assert_eq!(r.status, 415, "a shutdown without a JSON content type is refused");
    for ct in ["application/json", "application/json; charset=utf-8", "Application/JSON"] {
        let r = call("POST", "/api/mirror", &[("Authorization", &bearer), ("Content-Type", ct)], Some(on));
        assert_eq!((r.status, r.json()), (200, json!({ "mirror": false })), "Content-Type {ct}");
    }

    // Bodies, IDs and routes the API cannot take: refused as JSON, a body that does not fit with 400.
    let json_ct = [("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
    for (method, path, body) in [
        ("POST", "/api/mirror", Some(r#"{"on": "yes"}"#)),
        ("POST", "/api/get", Some(r#"{"target": "00000000", "nope": 1}"#)),
        ("POST", "/api/mirror", Some(r#"{"on": "#)),
        ("POST", "/api/mirror", Some("[]")),
        ("GET", "/api/import/abc", None),
        ("GET", "/api/no-such-route", None),
        ("GET", "/api/mirror", None),
    ] {
        let r = call(method, path, &json_ct, body);
        let want = match path {
            "/api/no-such-route" => 404,
            "/api/mirror" if method == "GET" => 405,
            _ => 400,
        };
        assert_eq!(r.status, want, "{method} {path} {body:?}: {}", r.body);
        assert!(r.json()["error"].as_str().is_some_and(|m| !m.is_empty()), "{method} {path} {body:?}: {}", r.body);
    }

    // Only the token: a cookie, even one holding the token, is no way in; there is no web page and no login link.
    let cookie = format!("szn_session={}", d.token);
    let r = call("GET", "/api/status", &[("Cookie", &cookie)], None);
    assert_eq!(r.status, 401, "a cookie: {}", r.body);
    for (method, path) in [("GET", "/"), ("GET", "/login?t=00"), ("GET", "/ui/app.js"), ("POST", "/api/ui/login")] {
        let r = call(method, path, &[], None);
        assert_eq!(r.status, 401, "{method} {path} without the token: {}", r.body);
        let r = call(method, path, &json_ct, (method == "POST").then_some("{}"));
        assert_eq!(r.status, 404, "{method} {path}: {}", r.body);
        assert!(r.header("set-cookie").is_none());
    }
    // Every answer: nothing in it may load or run, and it may not be framed.
    let r = call("GET", "/api/status", &[("Authorization", &bearer)], None);
    let csp = r.header("content-security-policy").unwrap_or_default().to_owned();
    assert!(csp.starts_with("default-src 'none'") && csp.contains("frame-ancestors 'none'"), "{csp}");
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));

    // No CORS headers, whatever the request.
    let origin = ("Origin", "http://evil.example");
    call("GET", "/api/status", &[origin, ("Authorization", &bearer)], None);
    let pre = [origin, ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "authorization")];
    call("OPTIONS", "/api/status", &pre, None);
    let mut pre_token = pre.to_vec();
    pre_token.push(("Authorization", &bearer));
    let r = call("OPTIONS", "/api/mirror", &pre_token, None);
    assert_ne!(r.status / 100, 2, "no preflight answer: {}", r.body);
    for (what, headers) in &seen {
        assert!(headers.iter().all(|(k, _)| !k.starts_with("access-control-")), "{what}: {headers:?}");
    }
    assert!(seen.len() > 30);
    d.stop();
}

/// A library folder, its scan and status; import candidates; an import reviewed, edited and signed; the record
/// shown, searched, found by `whois` from one of its files, and its log checked.
/// The download folder (SPEC §10, `POST /api/settings`): changed while the daemon runs, written to `config.toml`,
/// made a library folder in place of the previous one when that holds nothing.
#[test]
fn download_folder_setting() {
    let d = Daemon::start("");
    let first = szn_sys::path::canonical(d.tmp.path().join("downloads")).unwrap();
    assert_eq!(d.get("/api/status")["download_dir"], json!(first));
    assert_eq!(folder(&d, &first)["shared"], true);

    let second = d.tmp.path().join("music").join("Sazanami");
    let v = d.post("/api/settings", json!({ "download_dir": second }));
    let second = szn_sys::path::canonical(&second).unwrap();
    assert_eq!((v["download_dir"].clone(), v["download_dir_shared"].clone()), (json!(second), json!(true)));
    assert_eq!(d.get("/api/status")["download_dir"], json!(second));
    assert_eq!(folder(&d, &second)["shared"], true);
    assert!(folder(&d, &first).is_null(), "the empty previous download folder is no library folder any more");
    let config = std::fs::read_to_string(d.data.join("config.toml")).unwrap();
    let c: szn_daemon::config::Config = toml::from_str(&config).unwrap();
    assert_eq!(c.download_dir.as_deref(), Some(second.as_path()), "{config}");
    assert!(!c.mdns && c.api_listen.port() == 0, "the other settings stay: {config}");
    assert_eq!(config.matches("download_dir =").count(), 1, "{config}");

    // A previous download folder that holds files stays a library folder.
    std::fs::write(second.join("kept.txt"), b"x").unwrap();
    d.post("/api/library/scan", json!({ "path": second }));
    let third = d.dir("third");
    d.post("/api/settings", json!({ "download_dir": third }));
    assert!(!folder(&d, &second).is_null());
    assert!(!folder(&d, &szn_sys::path::canonical(&third).unwrap()).is_null());

    for bad in [
        json!({ "download_dir": "relative/folder" }),
        json!({ "download_dir": d.data }),
        json!({ "download_dir": d.data.join("cache") }),
        json!({ "download_dir": d.tmp.path() }),
        json!({ "download_dir": third, "no_such_setting": "%title%" }),
        json!({}),
    ] {
        assert!(d.client.post("/api/settings", &bad).is_err(), "{bad}");
    }
    assert_eq!(d.get("/api/status")["download_dir"], json!(szn_sys::path::canonical(&third).unwrap()));
}

#[test]
fn library_import_and_record() {
    if !have("flac") {
        return;
    }
    let d = Daemon::start("");
    let lib = d.dir("lib");
    let rip = write_rip(&lib.join(ALBUM), &tidewater(Layout::Tracks, Codec::Flac { level: 8 })).unwrap();
    let lib = szn_sys::path::canonical(&lib).unwrap();
    let rip_dir = lib.join(ALBUM);
    assert_eq!(rip.files.len(), 6, "{:?}", rip.files);

    // The library folder, scanned in the background when added (by the API and by the watcher, one after the
    // other: the last report may be either scan's).
    let added = d.post("/api/library/add", json!({ "path": lib, "shared": true }));
    assert_eq!(added["path"], json!(lib));
    assert_eq!((added["shared"].clone(), added["scanning"].clone()), (json!(true), json!(true)));
    let counts =
        |f: &Value| ["files", "zips", "audio_files", "tracks", "pcm_ids"].map(|k| f[k].as_u64().unwrap_or_default());
    let scanned = |d: &Daemon| {
        let f = folder(d, &lib);
        !f["last_report"].is_null() && f["scanning"].is_null() && counts(&f) == [6, 0, 4, 4, 4]
    };
    assert!(wait_for(common::daemon::SLOW, || scanned(&d)).is_some(), "{}", folder(&d, &lib));
    let f = folder(&d, &lib);
    assert_eq!(f["shared"], true);
    assert_eq!(f["errors"], json!([]));
    let rep = &f["last_report"];
    assert_eq!(rep["seen"], 6, "{rep}");
    assert_eq!(rep["indexed"].as_u64().unwrap() + rep["unchanged"].as_u64().unwrap(), 6, "{rep}");
    // Scanning again reads nothing.
    let again = d.post("/api/library/scan", json!({ "path": lib }));
    assert_eq!(again["errors"], 0);
    let rep = &again["reports"][0];
    assert_eq!(
        ["seen", "unchanged", "files_read", "decoded", "indexed", "removed"].map(|k| rep[k].as_u64().unwrap()),
        [6, 6, 0, 0, 0, 0],
        "{rep}"
    );
    assert_eq!(again["folders"].as_array().unwrap().len(), 2, "the download folder and this one");

    // The rip is a candidate.
    let c = d.get("/api/import/candidates");
    let cands = c["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 1, "{c}");
    let cand = &cands[0];
    assert_eq!(cand["path"], json!(rip_dir));
    assert_eq!((cand["kind"].clone(), cand["zip"].clone()), (json!("rip"), json!(false)));
    assert_eq!(["audio_files", "tracks", "logs", "cues"].map(|k| cand[k].as_u64().unwrap()), [4, 4, 1, 1]);
    assert_eq!(hexes(&cand["pcm_ids"]).into_iter().collect::<BTreeSet<_>>(), rip_hexes(&rip).into_iter().collect());
    assert_eq!((cand["imported"].clone(), cand["records"].clone()), (json!(false), json!([])));

    // Import: every file with its role, the tracks, the findings.
    let (id, v) = d.import(&rip_dir);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!(v["blocked"], false);
    let files = v["files"].as_array().unwrap();
    let roles: Vec<(Option<&str>, &str)> =
        files.iter().map(|f| (f["path"].as_str(), f["role"].as_str().unwrap())).collect();
    let cue = rip.cue.clone().unwrap();
    let log = rip.log.clone().unwrap();
    let mut want: Vec<(Option<&str>, &str)> = rip.audio.iter().map(|a| (Some(a.as_str()), "audio")).collect();
    want.push((Some(log.as_str()), "log"));
    want.push((Some(cue.as_str()), "cue"));
    want.sort();
    want.push((None, "tags"));
    assert_eq!(roles, want, "{}", v["files"]);
    assert!(files.iter().all(|f| f["dropped"] == false));
    let tracks = v["tracks"].as_array().unwrap();
    assert_eq!(tracks.iter().map(|t| t["pcm_id"].as_str().unwrap().to_owned()).collect::<Vec<_>>(), rip_hexes(&rip));
    for (t, r) in tracks.iter().zip(&rip.tracks) {
        assert_eq!(t["n"], r.n);
        assert_eq!(t["file"], r.file.as_str());
        assert_eq!(t["frames"], r.frames);
        assert_eq!(t["crc32"], format!("{:08X}", r.cd.unwrap().crc32));
        assert_eq!((t["rate"].clone(), t["bits"].clone(), t["channels"].clone()), (json!(44100), json!(16), json!(2)));
    }
    let release = &v["release"];
    assert_eq!((release["title"].as_str(), release["artist"].as_str()), (Some(ALBUM), Some(ARTIST)));
    assert_eq!((release["kind"].as_str(), release["folder"].as_str()), (Some("cd"), Some(ALBUM)));
    assert_eq!(release["discs"][0]["cd"]["layout"], "tracks");
    assert_eq!(release["discs"][0]["cd"]["toc"].as_array().unwrap().len(), 3);
    // Findings: the log bound to the audio, its score; its paths (C:\Rips\…) name no user, so nothing personal.
    let findings = v["findings"].as_array().unwrap();
    let kinds: Vec<(&str, &str)> =
        findings.iter().map(|f| (f["severity"].as_str().unwrap(), f["kind"].as_str().unwrap())).collect();
    assert_eq!(kinds, [("info", "LogMismatch"), ("info", "LogDeduction"), ("info", "Other")], "{}", v["findings"]);
    assert!(findings.iter().all(|f| f["file"] == log.as_str()));
    let messages: Vec<&str> = findings.iter().map(|f| f["message"].as_str().unwrap()).collect();
    assert_eq!(messages, ["The log matches the audio (6 values checked)", "Log score 100", "The log has no checksum"]);
    let lines = v["texts"][&log].as_array().unwrap();
    assert!(lines.iter().any(|l| l.as_str().unwrap().contains("Filename C:\\Rips\\")), "the log holds paths");
    assert!(v["texts"][&log].as_array().unwrap().len() > 20 && v["texts"][&cue].as_array().unwrap().len() > 10);
    assert_eq!(v["tags"].as_array().unwrap().len(), 4, "one tags element per audio file");

    // Drop a non-audio file and take it back; audio cannot be dropped; a refused edit changes nothing.
    let edit = format!("/api/import/{id}/edit");
    let e = d.post(&edit, json!({ "drop": [cue] }));
    assert_eq!(e["dropped"], json!([cue]));
    let dropped: Vec<&Value> = e["files"].as_array().unwrap().iter().filter(|f| f["dropped"] == true).collect();
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0]["path"], cue.as_str());
    let e = d.post(&edit, json!({ "undrop": [cue] }));
    assert_eq!(e["dropped"], json!([]));
    assert!(e["files"].as_array().unwrap().iter().all(|f| f["dropped"] == false));
    let audio = &rip.audio[1];
    let msg = d.post_refused(&edit, json!({ "drop": [audio] }), 400);
    assert_eq!(msg, format!("{audio} is audio of the release; audio cannot be dropped"));
    let msg = d.post_refused(&edit, json!({ "drop": ["Liner Notes.txt"] }), 400);
    assert_eq!(msg, "no file Liner Notes.txt in the release");
    let msg = d.post_refused(&edit, json!({ "drop": [cue, audio] }), 400);
    assert!(msg.contains("audio cannot be dropped"), "{msg}");
    let msg = d.post_refused(&edit, json!({ "drop": [log], "set": { "nope": "1" } }), 400);
    assert_eq!(msg, "unknown field nope");
    let msg = d.post_refused(&edit, json!({ "set": { "catalog": "TDW-0001", "title": "" } }), 400);
    assert_eq!(msg, "title cannot be empty");
    let v = d.get(&format!("/api/import/{id}"));
    assert_eq!(v["dropped"], json!([]), "refused edits change nothing");
    assert!(v["release"].get("catalog").is_none(), "refused edits change nothing");

    // Field edits, as `szn import --set`.
    let e = d.post(
        &edit,
        json!({ "set": { "catalog": "TDW-0042", "date": "2026-11-28", "label": "Fictional Records",
                         "title_latin": "Tidewater Glass (Latin)" } }),
    );
    let r = &e["release"];
    assert_eq!(
        ["catalog", "date", "label", "title_latin"].map(|k| r[k].as_str().unwrap_or_default().to_owned()),
        ["TDW-0042", "2026-11-28", "Fictional Records", "Tidewater Glass (Latin)"]
    );
    let e = d.post(&edit, json!({ "set": { "title_latin": "" } }));
    assert!(e["release"].get("title_latin").is_none(), "an empty value removes an optional field");
    let version = e["release"]["version"].as_str().unwrap().to_owned();

    // Sign.
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert!(is_hex64(&s["entry"]) && is_hex64(&s["version"]), "{s}");
    assert_eq!(s["version"], version.as_str());
    assert_eq!((s["log_score"].clone(), s["accurate_rip"].clone()), (json!(100), json!(false)));
    let entry = s["entry"].as_str().unwrap().to_owned();
    let msg = d.post_refused(&format!("/api/import/{id}/sign"), json!({}), 400);
    assert_eq!(msg, format!("already signed as {entry}"));
    let v = d.get(&format!("/api/import/{id}"));
    assert_eq!((v["state"].as_str(), v["entry"].as_str()), (Some("signed"), Some(entry.as_str())));
    let list = d.get("/api/import");
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!((list[0]["id"].clone(), list[0]["state"].clone()), (json!(id), json!("signed")));

    // The record: shown by its version, found by search.
    let page = d.get(&format!("/api/show/{version}"));
    assert_eq!(page["record"], entry.as_str());
    let rec = &page["records"][&entry];
    assert_eq!((rec["title"].as_str(), rec["artist"].as_str()), (Some(ALBUM), Some(ARTIST)));
    assert_eq!((rec["catalog"].as_str(), rec["label"].as_str()), (Some("TDW-0042"), Some("Fictional Records")));
    assert_eq!((rec["visible"].clone(), rec["retracted"].clone()), (json!(true), json!(false)));
    assert_eq!((rec["track_count"].clone(), rec["held_tracks"].clone()), (json!(4), json!(4)));
    assert_eq!(rec["author"]["class"], "own");
    let files: Vec<&str> = rec["files"].as_array().unwrap().iter().map(|f| f["role"].as_str().unwrap()).collect();
    assert_eq!(files.iter().copied().collect::<BTreeSet<_>>(), BTreeSet::from(["log", "cue", "tags"]));
    assert_eq!(page["versions"].as_array().unwrap().len(), 1);
    assert_eq!(page["versions"][0]["version"], version.as_str());
    assert_eq!(page["versions"][0]["log_score"], 100);
    assert_eq!(page["versions"][0]["records"], json!([entry]));
    assert_eq!(d.get(&format!("/api/show/{entry}"))["record"], entry.as_str(), "shown by its entry ID");
    assert_eq!(d.get(&format!("/api/show/{}", &entry[..12]))["record"], entry.as_str(), "or a prefix");
    for q in ["Ti", "gl", "tidewater", "TIDEWATER GLASS", "TDW-0042", "lantern"] {
        let hits = d.get(&format!("/api/search?q={}", szn_daemon::client::query(q)));
        let hits = hits.as_array().unwrap();
        assert_eq!(hits.len(), 1, "{q}: {hits:?}");
        assert_eq!((hits[0]["entry"].as_str(), hits[0]["version"].as_str()), (Some(entry.as_str()), Some(&*version)));
        assert_eq!((hits[0]["title"].as_str(), hits[0]["class"].as_str()), (Some(ALBUM), Some("own")));
    }
    for q in ["zq", "harbour lights"] {
        assert_eq!(d.get(&format!("/api/search?q={}", szn_daemon::client::query(q))), json!([]), "{q}");
    }

    // whois on one track file: the record, and its log checked against the claims and against this file.
    let tone = &rip.tracks[2];
    let w = d.post("/api/whois", json!({ "path": rip_dir.join(&tone.file), "lookup": false }));
    let wt = w["tracks"].as_array().unwrap();
    assert_eq!(wt.len(), 1, "{w}");
    assert_eq!(wt[0]["pcm_id"], tone.pcm_id.unwrap().to_hex());
    assert_eq!((wt[0]["via"].as_str(), wt[0]["in_library"].clone()), (Some("index"), json!(true)));
    assert_eq!(wt[0]["frames"], tone.frames);
    let recs = wt[0]["records"].as_array().unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!((recs[0]["entry"].as_str(), recs[0]["n"].clone()), (Some(entry.as_str()), json!(2)));
    assert_eq!((recs[0]["track_title"].as_str(), recs[0]["visible"].clone()), (Some("Tone"), json!(true)));
    assert_eq!(recs[0]["crc32_matches_record"], true);
    let logs = recs[0]["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!((logs[0]["path"].as_str(), logs[0]["score"].clone()), (Some(log.as_str()), json!(100)));
    assert_eq!(logs[0]["binding"]["ok"], true);
    let this = &logs[0]["this_file"];
    assert_eq!(this["ok"], true, "{this}");
    let checks = this["checks"].as_array().unwrap();
    assert!(!checks.is_empty() && checks.iter().all(|c| c["track"] == 2 && c["ok"] == true), "{this}");
    assert!(checks.iter().any(|c| c["value"] == "Copy CRC" && c["log"] == format!("{:08X}", tone.cd.unwrap().crc32)));
    assert_eq!(w["lookups"], Value::Null, "no lookups without a network");

    // The log.
    let l = d.get(&format!("/api/log/{entry}"));
    assert_eq!((l["record"].as_str(), l["title"].as_str()), (Some(entry.as_str()), Some(ALBUM)));
    let logs = l["logs"].as_array().unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!((logs[0]["ripper"].as_str(), logs[0]["score"].clone()), (Some("Eac"), json!(100)));
    assert_eq!(logs[0]["deductions"], json!([]));
    let binding = &logs[0]["binding"];
    assert_eq!(binding["ok"], true);
    let bound: BTreeSet<u64> =
        binding["checks"].as_array().unwrap().iter().filter_map(|c| c["track"].as_u64()).collect();
    assert_eq!(bound, BTreeSet::from([1, 2, 3]), "{binding}");
    let text = logs[0]["text"].as_str().unwrap();
    assert!(text.contains("Exact Audio Copy") && text.contains(ALBUM), "{text}");
    let msg = d.get_refused(&format!("/api/log/{entry}?disc=2"), 400);
    assert_eq!(msg, "the record has no log for disc 2");

    // The candidate is now imported, and the node holds two entries of its own.
    let c = d.get("/api/import/candidates");
    assert_eq!(
        (c["candidates"][0]["imported"].clone(), c["candidates"][0]["records"].clone()),
        (json!(true), json!([entry]))
    );
    assert_eq!(d.get("/api/status")["own_entries"], 2);

    // Removed, the folder leaves the index; added again, it is scanned again.
    let id = folder(&d, &lib)["id"].clone();
    assert_eq!(d.post("/api/library/remove", json!({ "path": lib })), json!({ "removed": id }));
    assert_eq!(folder(&d, &lib), Value::Null);
    assert_eq!(d.get("/api/import/candidates"), json!({ "candidates": [] }));
    let msg = d.post_refused("/api/library/remove", json!({ "path": lib }), 400);
    assert_eq!(msg, format!("{} is not a library folder", lib.display()));
    d.post("/api/library/add", json!({ "path": lib }));
    assert!(wait_for(common::daemon::SLOW, || scanned(&d)).is_some(), "{}", folder(&d, &lib));
    assert_eq!(d.get("/api/import/candidates")["candidates"][0]["records"], json!([entry]));
    let msg = d.post_refused("/api/library/add", json!({ "path": d.data }), 400);
    assert_eq!(msg, "a library folder cannot hold the node's data folder or be inside it");
    // Inside it too, a `downloads` there included when the download folder lies elsewhere.
    let inner = d.data.join("downloads").join("x");
    std::fs::create_dir_all(&inner).unwrap();
    let msg = d.post_refused("/api/library/add", json!({ "path": inner }), 400);
    assert_eq!(msg, "a library folder cannot hold the node's data folder or be inside it");
    d.stop();
}

/// A library folder no one signed is a local release (`local-…`); once signed, its local id names the signed
/// release, so a release page opened on the folder shows the record (class `own`) and no longer offers to sign it.
#[test]
fn signed_folder_keeps_its_local_id() {
    let d = Daemon::start("");
    let lib = d.dir("lib");
    let spec = tidewater(Layout::Tracks, Codec::FlacInternal);
    write_rip(&lib.join(ALBUM), &spec).unwrap();
    let lib = szn_sys::path::canonical(&lib).unwrap();
    let rip_dir = lib.join(ALBUM);
    d.post("/api/library/add", json!({ "path": lib, "shared": true }));
    let releases = |d: &Daemon| d.get("/api/browse?kind=releases")["items"].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    let found = wait_for(common::daemon::SLOW, || {
        rows = releases(&d);
        rows.len() == 1 && rows[0]["tracks"] == 4
    });
    assert!(found.is_some(), "{rows:?}");
    let local = rows[0]["id"].as_str().unwrap().to_owned();
    assert!(local.starts_with("local-") && rows[0]["class"] == "local", "{}", rows[0]);
    let page = d.get(&format!("/api/release/{local}"));
    assert_eq!((page["id"].as_str(), page["class"].as_str()), (Some(local.as_str()), Some("local")));

    let (id, v) = d.import(&rip_dir);
    assert_eq!(v["state"], "ready", "{v}");
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    let version = s["version"].as_str().unwrap();
    let rows = releases(&d);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0]["id"].as_str(), rows[0]["class"].as_str()), (Some(version), Some("own")));
    let page = d.get(&format!("/api/release/{local}"));
    assert_eq!((page["id"].as_str(), page["class"].as_str()), (Some(version), Some("own")), "{page}");
    assert_eq!(page["record"], s["entry"]);
    assert_eq!(page["path"], json!(rip_dir));
    d.stop();
}

/// The `sharing` of an import's view, from the library folders as they are when it is read: outside every library
/// folder, the release folder, or the folder holding the ZIP with the count of the other files and folders in it; in a
/// library folder that is not shared, that folder; in a shared one (the deepest library folder decides), none.
/// `library add` on a library folder changes whether it is shared, and says whether it changed.
#[test]
fn import_sharing() {
    let d = Daemon::start("");
    let spec = RipSpec { log: None, cue: false, ..tidewater(Layout::Tracks, Codec::FlacInternal) };
    let incoming = d.dir("incoming");
    write_rip(&incoming.join(ALBUM), &spec).unwrap();
    let incoming = szn_sys::path::canonical(&incoming).unwrap();
    let rip_dir = incoming.join(ALBUM);
    let zip = incoming.join(format!("{ALBUM}.zip"));
    szn_fixtures::zip_dir(&rip_dir, &zip, Some(ALBUM)).unwrap();
    std::fs::write(incoming.join("notes.txt"), "made-up notes").unwrap();
    std::fs::write(incoming.join(".hidden"), "").unwrap();

    // Outside every library folder.
    let (dir_id, v) = d.import(&rip_dir);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!(v["sharing"], json!({ "folder": rip_dir, "library": false, "others": 0 }));
    let (zip_id, v) = d.import(&zip);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!(
        v["sharing"],
        json!({ "folder": incoming, "library": false, "others": 2 }),
        "the rip folder and notes.txt; hidden names left out"
    );
    let sharing = |id: u64| d.get(&format!("/api/import/{id}"))["sharing"].clone();

    // In a library folder that is not shared.
    let added = d.post("/api/library/add", json!({ "path": incoming, "shared": false, "scan": false }));
    assert_eq!(
        (added["added"].clone(), added["changed"].clone(), added["shared"].clone()),
        (json!(true), json!(true), json!(false))
    );
    let lib = json!({ "folder": incoming, "library": true });
    assert_eq!(sharing(dir_id), lib);
    assert_eq!(sharing(zip_id), lib);
    assert_eq!(d.post(&format!("/api/import/{dir_id}/edit"), json!({}))["sharing"], lib, "edits answer the view");

    // A shared library folder inside it: the deepest library folder decides.
    d.post("/api/library/add", json!({ "path": rip_dir, "shared": true, "scan": false }));
    assert_eq!(sharing(dir_id), Value::Null);
    assert_eq!(sharing(zip_id), lib);

    // `library add` on a library folder: its sharing changes, without a scan.
    let on = d.post("/api/library/add", json!({ "path": incoming, "shared": true }));
    assert_eq!(
        on,
        json!({ "id": added["id"], "path": incoming, "shared": true, "groups": [], "scanning": false,
                "added": false, "changed": true })
    );
    assert_eq!(folder(&d, &incoming)["shared"], true);
    assert_eq!(sharing(zip_id), Value::Null);
    let again = d.post("/api/library/add", json!({ "path": incoming, "shared": true }));
    assert_eq!((again["added"].clone(), again["changed"].clone()), (json!(false), json!(false)));
    let off = d.post("/api/library/add", json!({ "path": incoming, "shared": false }));
    assert_eq!(
        (off["id"].clone(), off["shared"].clone(), off["changed"].clone()),
        (added["id"].clone(), json!(false), json!(true))
    );
    assert_eq!(folder(&d, &incoming)["shared"], false);
    assert_eq!(sharing(zip_id), lib);
    assert_eq!(sharing(dir_id), Value::Null, "its own library folder is still shared");
    assert_eq!(d.get("/api/library")["folders"].as_array().unwrap().len(), 3, "the download folder and these two");

    // Signing does not depend on it.
    let s = d.post(&format!("/api/import/{zip_id}/sign"), json!({}));
    assert!(is_hex64(&s["entry"]), "{s}");
    d.stop();
}

/// The image rip and the tracks rip of one disc give the same tracks and the same version.
#[test]
fn image_and_tracks_rips_give_one_version() {
    if !have("flac") {
        return;
    }
    let d = Daemon::start("");
    let src = d.dir("rips");
    let tracks = write_rip(&src.join("Tracks"), &tidewater(Layout::Tracks, Codec::Flac { level: 8 })).unwrap();
    let image = write_rip(&src.join("Image"), &tidewater(Layout::Image, Codec::Flac { level: 0 })).unwrap();
    assert_eq!(rip_hexes(&tracks), rip_hexes(&image));
    let (ti, tv) = d.import(&tracks.dir);
    // Fields set with the import request, as `szn import --set`, are applied when the draft is ready.
    let ii =
        d.post("/api/import", json!({ "path": image.dir, "set": { "catalog": "TDW-0042" } }))["id"].as_u64().unwrap();
    let iv = d.wait_import(ii);
    assert_eq!(iv["release"]["catalog"], "TDW-0042");
    assert!(tv["release"].get("catalog").is_none());
    assert_eq!((tv["state"].as_str(), iv["state"].as_str()), (Some("ready"), Some("ready")), "{iv}");
    assert_eq!(iv["blocked"], false, "{}", iv["findings"]);
    let ids = |v: &Value| v["tracks"].as_array().unwrap().iter().map(|t| t["pcm_id"].clone()).collect::<Vec<_>>();
    assert_eq!(ids(&iv), ids(&tv));
    assert_eq!(ids(&tv).iter().map(|v| v.as_str().unwrap().to_owned()).collect::<Vec<_>>(), rip_hexes(&tracks));
    // The image is one file, cut by the cue at the same frames.
    let image_file = &image.audio[0];
    assert!(iv["tracks"].as_array().unwrap().iter().all(|t| t["file"] == image_file.as_str()));
    let slices: Vec<Value> = iv["tracks"].as_array().unwrap().iter().map(|t| t["slice"].clone()).collect();
    let want: Vec<Value> = image.tracks.iter().map(|t| json!([t.start, t.start + t.frames])).collect();
    assert_eq!(slices, want);
    assert_eq!(iv["files"].as_array().unwrap().iter().filter(|f| f["role"] == "audio").count(), 1);
    let (td, id) = (&tv["release"]["discs"][0], &iv["release"]["discs"][0]);
    assert_eq!((td["cd"]["layout"].as_str(), id["cd"]["layout"].as_str()), (Some("tracks"), Some("image")));
    assert_eq!(td["cd"]["toc_id"], id["cd"]["toc_id"]);
    assert_eq!(tv["release"]["version"], iv["release"]["version"]);

    let ts = d.post(&format!("/api/import/{ti}/sign"), json!({}));
    let is = d.post(&format!("/api/import/{ii}/sign"), json!({}));
    assert_eq!(ts["version"], is["version"]);
    assert_ne!(ts["entry"], is["entry"]);
    // Logchecker's deductions for an EAC range rip (an image): 30 points, and 10 for gap handling it cannot see.
    assert_eq!((ts["log_score"].clone(), is["log_score"].clone()), (json!(100), json!(60)));
    let l = d.get(&format!("/api/log/{}", is["entry"].as_str().unwrap()));
    assert_eq!(
        l["logs"][0]["deductions"],
        json!(["Could not verify gap handling (-10 points)", "Range rip detected (-30 points)"])
    );
    assert_eq!(l["logs"][0]["binding"]["ok"], true, "the image's log binds to the record");
    // One version with both records.
    let page = d.get(&format!("/api/show/{}", ts["version"].as_str().unwrap()));
    assert_eq!(page["versions"].as_array().unwrap().len(), 1, "{}", page["versions"]);
    let recs: BTreeSet<String> = hexes(&page["versions"][0]["records"]).into_iter().collect();
    let want: BTreeSet<String> = [&ts["entry"], &is["entry"]].iter().map(|e| e.as_str().unwrap().to_owned()).collect();
    assert_eq!(recs, want);
    assert_eq!(page["records"].as_object().unwrap().len(), 2);
    d.stop();
}

/// A 20-bit FLAC file (v1 takes 16 or 24 bits) blocks signing.
#[test]
fn refused_audio_blocks_signing() {
    if !have("flac") {
        return;
    }
    let d = Daemon::start("");
    let spec = RipSpec {
        format: szn_model::PcmFormat { rate: 44100, bits: 20, channels: 2 },
        htoa: None,
        tracks: vec![szn_fixtures::TrackSpec::new(
            "Undertow",
            100 * szn_fixtures::SECTOR,
            szn_fixtures::Signal::Noise { seed: 7 },
        )],
        codec: Codec::Flac { level: 5 },
        log: None,
        cue: false,
        ..tidewater(Layout::Tracks, Codec::Flac { level: 5 })
    };
    let rip = write_rip(&d.dir("rips").join("Twenty Bit"), &spec).unwrap();
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!(v["blocked"], true);
    let blocking: Vec<&Value> =
        v["findings"].as_array().unwrap().iter().filter(|f| f["severity"] == "blocking").collect();
    assert_eq!(blocking.len(), 1, "{}", v["findings"]);
    assert_eq!(
        (blocking[0]["kind"].as_str(), blocking[0]["file"].as_str()),
        (Some("Unsupported"), Some(&*rip.audio[0]))
    );
    let msg = d.post_refused(&format!("/api/import/{id}/sign"), json!({}), 400);
    assert!(msg.starts_with("the release cannot be signed: "), "{msg}");
    assert!(msg.contains(blocking[0]["message"].as_str().unwrap()), "{msg}");
    assert_eq!(d.get(&format!("/api/import/{id}"))["state"], "ready", "still under review");
    assert_eq!(d.get("/api/status")["own_entries"], 1, "nothing signed");
    assert_eq!(d.post(&format!("/api/import/{id}/discard"), json!({})), json!({ "discarded": id }));
    assert_eq!(d.get("/api/import"), json!([]));
    assert_eq!(d.get_refused(&format!("/api/import/{id}"), 400), format!("no import {id}"));
    d.stop();
}

/// Follows and their order, trust, block, profile, notes, retract, devices.
#[test]
fn social_actions() {
    let d = Daemon::start("");
    // A record to act on (this workspace's FLAC encoder: no tools needed).
    let spec = RipSpec { log: None, cue: false, ..tidewater(Layout::Tracks, Codec::FlacInternal) };
    let rip = write_rip(&d.dir("rips").join(ALBUM), &spec).unwrap();
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let signed = d.post(&format!("/api/import/{id}/sign"), json!({}));
    let (entry, version) =
        (signed["entry"].as_str().unwrap().to_owned(), signed["version"].as_str().unwrap().to_owned());
    assert_eq!(signed["log_score"], Value::Null, "no log");

    // Follows, in priority order.
    let me = d.get("/api/link");
    let my_key = me["key"].as_str().unwrap().to_owned();
    assert_eq!(me["link"], follow_link(&szn_model::key_from_text(&my_key, KeyRole::Identity).unwrap()));
    let (k7, k8) = (identity(7), identity(8));
    assert_eq!(d.post("/api/follow", json!({ "key": k7 })), json!({ "following": k7 }));
    let link8 = follow_link(&TestIdentity::new(8).key());
    assert_eq!(d.post("/api/follow", json!({ "key": link8 })), json!({ "following": k8 }), "by follow link");
    let keys = |v: &Value, list: &str| {
        v[list].as_array().unwrap().iter().map(|a| a["key"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(keys(&d.get("/api/follows"), "following"), [k7.clone(), k8.clone()]);
    let f = d.post("/api/follows/order", json!({ "keys": [k8] }));
    assert_eq!(keys(&f, "following"), [k8.clone(), k7.clone()]);
    assert_eq!(d.post_refused("/api/follow", json!({ "key": my_key }), 400), "that is your own identity");
    let msg = d.post_refused("/api/follow", json!({ "key": "szn1notakey" }), 400);
    assert!(msg.contains("is not an identity key or follow link"), "{msg}");
    assert_eq!(d.post("/api/unfollow", json!({ "key": k7 })), json!({ "unfollowed": k7 }));
    let f = d.get("/api/follows");
    assert_eq!(keys(&f, "following"), std::slice::from_ref(&k8));
    assert_eq!(
        (f["following"][0]["class"].as_str(), f["following"][0]["priority"].clone()),
        (Some("followed"), json!(1))
    );

    // Trust, block, unblock: published entries.
    let k9 = identity(9);
    let k10 = identity(10);
    let mut published = vec![entry.clone()];
    let trust =
        d.post("/api/trust", json!({ "key": k9, "text": "careful ripper" }))["entry"].as_str().unwrap().to_owned();
    published.push(trust.clone());
    let e = d.get(&format!("/api/entries/{trust}"));
    assert_eq!((e["type"].as_str(), e["status"].as_str()), (Some("trust"), Some("valid")), "{e}");
    let f = d.get("/api/follows");
    assert_eq!(keys(&f, "trusted"), std::slice::from_ref(&k9), "trusted by the user, not followed: {f}");
    assert_eq!(f["trusted"][0]["by"], json!([my_key]));
    let untrust = d.post("/api/untrust", json!({ "key": k9 }))["entry"].as_str().unwrap().to_owned();
    published.push(untrust.clone());
    assert_eq!(d.get(&format!("/api/entries/{untrust}"))["type"], "untrust");
    assert_eq!(keys(&d.get("/api/follows"), "trusted"), Vec::<String>::new());
    let block =
        d.post("/api/block", json!({ "key": k10, "text": "mislabelled rips" }))["entry"].as_str().unwrap().to_owned();
    published.push(block.clone());
    assert_eq!(d.get(&format!("/api/entries/{block}"))["type"], "block");
    assert_eq!(keys(&d.get("/api/follows"), "blocked"), std::slice::from_ref(&k10));
    assert_eq!(d.post_refused("/api/block", json!({ "key": my_key }), 400), "that is your own identity");
    let unblock = d.post("/api/unblock", json!({ "key": k10 }))["entry"].as_str().unwrap().to_owned();
    published.push(unblock.clone());
    assert_eq!(d.get(&format!("/api/entries/{unblock}"))["type"], "unblock");
    assert_eq!(keys(&d.get("/api/follows"), "blocked"), Vec::<String>::new());

    // Profile.
    assert_eq!(d.get("/api/profile"), Value::Null);
    assert_eq!(d.post_refused("/api/profile", json!({ "about": "no name yet" }), 400), "a profile needs a name");
    let p1 = d.post("/api/profile", json!({ "name": "Fictional Listener", "about": "Tidal recordings" }));
    published.push(p1["entry"].as_str().unwrap().to_owned());
    let p = d.get("/api/profile");
    assert_eq!(
        (p["entry"].clone(), p["name"].as_str(), p["about"].as_str()),
        (p1["entry"].clone(), Some("Fictional Listener"), Some("Tidal recordings"))
    );
    assert_eq!(p["avatar"], Value::Null);
    let avatar = d.dir("img").join("avatar.png");
    let png: Vec<u8> = b"\x89PNG\r\n\x1a\nfictional avatar bytes".to_vec();
    std::fs::write(&avatar, &png).unwrap();
    let p2 = d.post("/api/profile", json!({ "about": "", "avatar": avatar }));
    published.push(p2["entry"].as_str().unwrap().to_owned());
    let p = d.get("/api/profile");
    assert_eq!(
        (p["entry"].clone(), p["name"].as_str(), p["about"].clone()),
        (p2["entry"].clone(), Some("Fictional Listener"), Value::Null)
    );
    let blob = p["avatar"].as_str().unwrap().to_owned();
    assert_eq!(blob, blake3::hash(&png).to_hex().as_str());
    let r = d.raw("GET", &format!("/api/blobs/{blob}"), &[("Authorization", &d.bearer())], None);
    assert_eq!((r.status, r.header("content-type"), &r.bytes[..]), (200, Some("image/png"), &png[..]));
    std::fs::write(&avatar, b"not an image").unwrap();
    let msg = d.post_refused("/api/profile", json!({ "avatar": avatar }), 400);
    assert_eq!(msg, "the avatar must be a JPEG or PNG file");
    assert_eq!(d.get("/api/status")["name"], "Fictional Listener");
    assert_eq!(d.get("/api/link")["name"], "Fictional Listener");

    // Notes: a metadata correction on the record, a bad rip mark on its version.
    let meta = d.post(
        "/api/note",
        json!({ "target": entry, "kind": "metadata", "fields": { "album": "Tidewater Glass (Remaster)" } }),
    )["entry"]
        .as_str()
        .unwrap()
        .to_owned();
    published.push(meta.clone());
    let msg = d.post_refused("/api/note", json!({ "target": entry, "kind": "metadata" }), 400);
    assert_eq!(msg, "a metadata note needs at least one --field");
    let msg = d.post_refused("/api/note", json!({ "target": entry, "kind": "loved" }), 400);
    assert_eq!(msg, "unknown note kind loved");
    let bad = d.post(
        "/api/note",
        json!({ "target": format!("version:{version}"), "kind": "bad_rip", "text": "clicks in track 2" }),
    )["entry"]
        .as_str()
        .unwrap()
        .to_owned();
    published.push(bad.clone());
    let page = d.get(&format!("/api/show/{entry}"));
    let rec = &page["records"][&entry];
    assert_eq!(rec["shown"]["title"], "Tidewater Glass (Remaster)", "the user's own correction applies");
    assert_eq!(rec["title"], ALBUM, "the record itself is unchanged");
    assert_eq!(rec["corrections"]["album"], json!({ "ALBUM": "Tidewater Glass (Remaster)" }));
    let notes = page["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2, "{notes:?}");
    let note = |id: &str| notes.iter().find(|n| n["id"] == id).unwrap_or_else(|| panic!("note {id}: {notes:?}"));
    assert_eq!((note(&meta)["kind"].as_str(), note(&meta)["applied"].clone()), (Some("metadata"), json!(true)));
    assert_eq!(note(&meta)["fields"], json!({ "ALBUM": "Tidewater Glass (Remaster)" }));
    assert_eq!((note(&bad)["kind"].as_str(), note(&bad)["applied"].clone()), (Some("bad_rip"), json!(true)));
    assert_eq!(note(&bad)["text"], "clicks in track 2");
    let v0 = &page["versions"][0];
    assert_eq!((v0["version"].as_str(), v0["flagged"].clone()), (Some(version.as_str()), json!(true)), "{v0}");
    assert!(v0["reasons"].as_array().unwrap().iter().any(|r| r["kind"] == "bad_rip" && r["note"] == bad.as_str()));

    // Retract the record: it is no longer visible or found.
    assert_eq!(d.get(&format!("/api/search?q={}", szn_daemon::client::query(ALBUM))).as_array().unwrap().len(), 1);
    let retract = d.post("/api/retract", json!({ "entry": entry }))["entry"].as_str().unwrap().to_owned();
    published.push(retract.clone());
    let rec = d.get(&format!("/api/show/{entry}"))["records"][&entry].clone();
    assert_eq!((rec["visible"].clone(), rec["retracted"].clone()), (json!(false), json!(true)));
    assert_eq!(d.get(&format!("/api/search?q={}", szn_daemon::client::query(ALBUM))), json!([]));
    assert_eq!(d.get(&format!("/api/entries/{retract}"))["type"], "retract");
    assert_eq!(
        d.post_refused("/api/retract", json!({ "entry": retract }), 400),
        "device, revoke and retract entries cannot be retracted"
    );

    // Devices: one, this computer's, which signed everything published above.
    let devs = d.get("/api/devices");
    assert_eq!(devs["identity"], my_key.as_str());
    let list = devs["devices"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{devs}");
    assert_eq!((list[0]["this"].clone(), list[0]["revoked"].clone()), (json!(true), json!(false)));
    assert_eq!(list[0]["key"], d.get("/api/status")["device"]);
    let key = list[0]["key"].as_str().unwrap();
    let signed_by = d.get(&format!("/api/devices/{}/entries", szn_daemon::client::query(key)));
    let got: BTreeSet<String> =
        signed_by.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(got, published.iter().cloned().collect::<BTreeSet<_>>());
    assert_eq!(d.get("/api/status")["own_entries"], published.len() + 1, "and the device entry");
    d.stop();
}

/// Several identities on one node (SPEC §10, Phase B2): an identity added without its root key waits for its
/// `device` entry before it can sign; `as` picks the identity by key, fingerprint or profile name; a revoked device
/// key cannot sign any more. Every identity of the node counts as followed (SPEC §6), whatever its device key's state.
#[test]
fn identities_and_acting_as() {
    use szn_model::{Device, EntryBody, Revoke, SecretKey, fingerprint};
    let d = Daemon::start("");
    let list = d.get("/api/identities");
    let ids = list["identities"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "{list}");
    let main = ids[0]["key"].as_str().unwrap().to_owned();
    assert_eq!((ids[0]["main"].clone(), ids[0]["state"].as_str()), (json!(true), Some("active")));
    assert_eq!(ids[0]["device"], d.get("/api/status")["device"]);

    // A group identity whose root key the test holds, as a founder elsewhere would.
    let root = SecretKey::from_seed(&[61; 32]);
    let group = key_to_text(&root.public(), KeyRole::Identity);
    let fp = fingerprint(&root.public(), KeyRole::Identity);
    let joined = d.post("/api/identities", json!({ "key": group }));
    assert_eq!(
        (joined["state"].as_str(), joined["new"].clone(), joined["main"].clone()),
        (Some("waiting"), json!(true), json!(false))
    );
    let device = joined["device"].as_str().unwrap().to_owned();
    assert!(device.starts_with("szd1"));
    assert_eq!(joined["device_fp"].as_str().unwrap(), &device[4..20]);
    let again = d.post("/api/identities", json!({ "key": group }));
    assert_eq!((again["device"].as_str(), again["new"].clone()), (Some(device.as_str()), json!(false)));
    assert_eq!(d.get("/api/status")["identities"], 2);

    // Before the founder adds the device key, signing as the group is refused.
    let msg = d.post_refused("/api/profile", json!({ "name": "Harbour Choir", "as": fp }), 400);
    assert!(msg.contains("waiting for the founder") && msg.contains(&device), "{msg}");
    let msg = d.post_refused("/api/trust", json!({ "key": identity(7), "as": group }), 400);
    assert!(msg.contains("waiting for the founder"), "{msg}");
    // The group already counts as followed: here, the founder's own device key reaching this node.
    let founder_dev = SecretKey::from_seed(&[62; 32]).public();
    let other =
        szn_daemon::state::sign_root(&root, EntryBody::Device(Device { key: founder_dev, label: None })).unwrap();
    let r = d.post("/api/entries", json!({ "wire": hex::encode(other.to_wire()) }));
    let e = d.get(&format!("/api/entries/{}", r["id"].as_str().unwrap()));
    assert_eq!((e["status"].as_str(), e["author"]["class"].as_str()), (Some("valid"), Some("followed")), "{e}");
    assert_eq!(d.get("/api/identities")["identities"][1]["state"], "waiting");
    assert_eq!(d.get("/api/follows")["following"], json!([]), "the main identity follows nobody");

    // The founder's `device` entry, signed with the root key.
    let dev_key = szn_model::key_from_text(&device, KeyRole::Device).unwrap();
    let add = szn_daemon::state::sign_root(&root, EntryBody::Device(Device { key: dev_key, label: None })).unwrap();
    let r = d.post("/api/entries", json!({ "wire": hex::encode(add.to_wire()) }));
    assert_eq!(r["outcome"], "Stored", "{r}");
    let ids = d.get("/api/identities");
    assert_eq!(ids["identities"][1]["state"], "active", "{ids}");

    // Acting as the group: by fingerprint prefix, by full key, by profile name (any case).
    let p = d.post("/api/profile", json!({ "name": "Harbour Choir", "as": &fp[..6] }));
    let e = d.get(&format!("/api/entries/{}", p["entry"].as_str().unwrap()));
    assert_eq!((e["author"]["key"].as_str(), e["status"].as_str()), (Some(group.as_str()), Some("valid")), "{e}");
    assert_eq!(d.get(&format!("/api/profile?as={group}"))["name"], "Harbour Choir");
    assert_eq!(d.get("/api/profile"), Value::Null, "the main identity has no profile");
    assert_eq!(d.get("/api/link?as=harbour%20choir")["key"], group.as_str());
    assert_eq!(d.get("/api/link")["key"], main.as_str());
    let t = d.post("/api/trust", json!({ "key": identity(7), "as": "Harbour Choir" }));
    let e = d.get(&format!("/api/entries/{}", t["entry"].as_str().unwrap()));
    assert_eq!(e["author"]["key"], group.as_str());
    let msg = d.post_refused("/api/trust", json!({ "key": group, "as": group }), 400);
    assert_eq!(msg, "that is your own identity");
    let msg = d.post_refused("/api/profile", json!({ "name": "x", "as": "Nobody Here" }), 400);
    assert!(msg.starts_with("no identity of this node is called Nobody Here; it holds "), "{msg}");
    let msg = d.post_refused("/api/profile", json!({ "name": "x", "as": identity(8) }), 400);
    assert!(msg.contains("is not an identity of this node"), "{msg}");

    // A release signed as the group; retracting it needs `as`.
    let spec = RipSpec { log: None, cue: false, ..tidewater(Layout::Tracks, Codec::FlacInternal) };
    let rip = write_rip(&d.dir("rips").join(ALBUM), &spec).unwrap();
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let signed = d.post(&format!("/api/import/{id}/sign"), json!({ "as": fp }));
    let entry = signed["entry"].as_str().unwrap().to_owned();
    assert_eq!(d.get(&format!("/api/entries/{entry}"))["author"]["key"], group.as_str());
    // On this node the group's record is followed, and its version has one trusted author.
    let page = d.get(&format!("/api/show/{}", signed["version"].as_str().unwrap()));
    let a = &page["records"][&entry]["author"];
    assert_eq!((a["class"].as_str(), a["priority"].clone()), (Some("followed"), json!(1)), "{page}");
    assert_eq!(page["versions"][0]["trusted_authors"], 1, "{page}");
    let msg = d.post_refused("/api/retract", json!({ "entry": entry }), 400);
    assert!(msg.contains("retract it with --as"), "{msg}");
    d.post("/api/retract", json!({ "entry": entry, "as": fp }));

    // Devices of the group (the founder's and this node's): this node's is marked.
    let devs = d.get(&format!("/api/devices?as={fp}"));
    assert_eq!(devs["identity"], group.as_str());
    let marked: Vec<&Value> = devs["devices"].as_array().unwrap().iter().filter(|x| x["this"] == true).collect();
    assert_eq!((marked.len(), marked[0]["key"].as_str()), (1, Some(device.as_str())), "{devs}");
    let signed_by = d.get(&format!("/api/devices/{}/entries?as={fp}", szn_daemon::client::query(&device)));
    let types: Vec<&str> = signed_by.as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["profile", "trust", "release", "retract"]);

    // The founder revokes the device key: the node can no longer sign as the group.
    let rev = szn_daemon::state::sign_root(
        &root,
        EntryBody::Revoke(Revoke { key: dev_key, keep: Some(vec![]), keep_blob: None }),
    )
    .unwrap();
    let r = d.post("/api/entries", json!({ "wire": hex::encode(rev.to_wire()) }));
    assert_eq!(d.get("/api/identities")["identities"][1]["state"], "revoked");
    assert_eq!(d.get(&format!("/api/entries/{}", r["id"].as_str().unwrap()))["author"]["class"], "followed");
    let msg = d.post_refused("/api/note", json!({ "target": entry, "kind": "comment", "text": "x", "as": fp }), 400);
    assert!(msg.contains("was revoked"), "{msg}");
    // The main identity signs as before.
    d.post("/api/profile", json!({ "name": "Fictional Listener" }));
    d.stop();
}

/// Per-author limits (SPEC §6, §10): set by size on follow and with `/api/limit`, doubled, put back to the default;
/// `quota` in follows and key info, the warnings in status near and over the limit; the refusals.
#[test]
fn limits() {
    use szn_model::{EntryBody, Profile};
    let d = Daemon::start("");
    let my_key = d.get("/api/link")["key"].as_str().unwrap().to_owned();
    let (k7, k8) = (identity(7), identity(8));
    let quota = |key: &str| d.get(&format!("/api/key/{key}"))["quota"].clone();

    // Followed with a limit: 2 GB scales the entry and per-day limits.
    assert_eq!(d.post("/api/follow", json!({ "key": k7, "limit": "2G" })), json!({ "following": k7 }));
    let f = d.get("/api/follows");
    assert_eq!(
        f["following"][0]["quota"],
        json!({
            "level": "ok", "measure": "blob_bytes", "used": 0, "of": 2_000_000_000u64,
            "entries": 0, "blob_bytes": 0, "busiest_day": 0,
            "limit": 2_000_000_000u64, "limit_entries": 400_000, "limit_per_day": 40_000,
            "default_limit": 1_000_000_000u64, "custom": true, "shared": false, "pool": null,
        }),
        "{f}"
    );
    assert_eq!(quota(&k7), f["following"][0]["quota"]);
    // Doubled, set by number and by size text, back to the default.
    let v = d.post("/api/limit", json!({ "key": k7, "limit": "double" }));
    assert_eq!((v["key"].as_str(), v["class"].as_str()), (Some(k7.as_str()), Some("followed")));
    assert_eq!(v["quota"]["limit"], 4_000_000_000u64);
    for (limit, bytes) in [
        (json!(1500), 1500u64),
        (json!("1.5GB"), 1_500_000_000),
        (json!("1 MiB"), 1 << 20),
        (json!("500m"), 500_000_000),
        (json!("250k"), 250_000),
    ] {
        assert_eq!(d.post("/api/limit", json!({ "key": k7, "limit": limit }))["quota"]["limit"], bytes, "{limit}");
    }
    let v = d.post("/api/limit", json!({ "key": k7, "limit": "default" }));
    assert_eq!((v["quota"]["limit"].clone(), v["quota"]["custom"].clone()), (json!(1_000_000_000u64), json!(false)));

    // Refusals; a follow with a bad limit does not follow.
    assert_eq!(
        d.post_refused("/api/limit", json!({ "key": my_key, "limit": "double" }), 400),
        "your identities have no limit"
    );
    let msg = d.post_refused("/api/limit", json!({ "key": k8, "limit": "1G" }), 400);
    assert!(msg.contains("neither followed nor trusted"), "{msg}");
    for bad in [json!("lots"), json!("1.2.3G"), json!("-5"), json!(""), json!(true)] {
        d.post_refused("/api/limit", json!({ "key": k7, "limit": bad }), 400);
    }
    assert_eq!(d.post_refused("/api/limit", json!({ "key": k7, "limit": 0 }), 400), "the limit is at least 1 byte");
    assert_eq!(d.post_refused("/api/limit", json!({ "key": k7 }), 400), "no limit given");
    assert!(d.post_refused("/api/follow", json!({ "key": k8, "limit": "lots" }), 400).contains("is not a size"));
    assert_eq!(d.get("/api/follows")["following"].as_array().unwrap().len(), 1);
    assert_eq!(quota(&k8), Value::Null);
    assert_eq!(quota(&my_key), Value::Null, "no quota for the node's identity");

    // k7's feed on this node: its device entry and a profile with a 200 KB avatar.
    let k7_id = TestIdentity::new(7);
    let avatar = vec![7u8; 200_000];
    let hash = d.post("/api/blobs", json!({ "hex": hex::encode(&avatar) }))["hash"].as_str().unwrap().to_owned();
    let profile = k7_id.sign(
        szn_model::conformance::T0 + 1,
        EntryBody::Profile(Profile {
            name: "Night Choir".into(),
            about: None,
            avatar: Some(szn_model::BlobHash(hex::decode(&hash).unwrap().try_into().unwrap())),
        }),
    );
    for e in [k7_id.device_entry(szn_model::conformance::T0), profile] {
        assert_eq!(d.post("/api/entries", json!({ "wire": hex::encode(e.to_wire()) }))["outcome"], "Stored");
    }
    assert_eq!(d.get("/api/status")["quota_warnings"], json!([]));
    // At 83 % of 240 KB: near.
    d.post("/api/limit", json!({ "key": k7, "limit": "240K" }));
    let w = d.get("/api/status")["quota_warnings"].clone();
    assert_eq!((w[0]["key"].as_str(), w[0]["name"].as_str()), (Some(k7.as_str()), Some("Night Choir")), "{w}");
    assert_eq!(
        (
            w[0]["quota"]["level"].as_str(),
            w[0]["quota"]["measure"].as_str(),
            w[0]["quota"]["used"].clone(),
            w[0]["quota"]["of"].clone()
        ),
        (Some("near"), Some("blob_bytes"), json!(200_000), json!(240_000))
    );
    // Over at 150 KB, the same numbers; doubled to 300 KB: no warning.
    d.post("/api/limit", json!({ "key": k7, "limit": 150_000 }));
    let w = d.get("/api/status")["quota_warnings"].clone();
    assert_eq!(
        (w[0]["quota"]["level"].as_str(), w[0]["quota"]["used"].clone(), w[0]["quota"]["of"].clone()),
        (Some("over"), json!(200_000), json!(150_000))
    );
    assert_eq!(d.get("/api/follows")["following"][0]["quota"]["level"], "over");
    let v = d.post("/api/limit", json!({ "key": k7, "limit": "double" }));
    assert_eq!((v["quota"]["limit"].clone(), v["quota"]["level"].as_str()), (json!(300_000), Some("ok")));
    assert_eq!(d.get("/api/status")["quota_warnings"], json!([]));
}
