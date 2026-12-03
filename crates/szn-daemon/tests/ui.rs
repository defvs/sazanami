//! The web UI (SPEC §10, Local API): the page and its files, the headers on every answer, and the routes the page
//! reads: pictures (JPEG and PNG only), text files, the release list, and the fields added for it. Names and files
//! are markup here; the API hands them back as JSON data, never as a page. (The browser tests in `tools/uitest` check
//! that the page shows them as text.)

mod common;

use std::path::Path;

use common::daemon::{Daemon, Raw, SLOW};
use common::wait_for;
use serde_json::{Value, json};
use szn_daemon::api::ui::CSP;
use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};
use szn_model::conformance::TestIdentity;
use szn_model::{KeyRole, key_to_text};

/// A 1×1 PNG.
const PNG: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478da636460f85f0f00\
                   02870180eb47ba920000000049454e44ae426082";

/// The headers every answer carries.
fn guarded(r: &Raw, what: &str) {
    assert_eq!(r.header("content-security-policy"), Some(CSP), "{what}");
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"), "{what}");
    assert_eq!(r.header("x-frame-options"), Some("DENY"), "{what}");
    assert_eq!(r.header("referrer-policy"), Some("no-referrer"), "{what}");
    assert!(r.header("access-control-allow-origin").is_none(), "{what}: no CORS");
}

fn folder(d: &Daemon, path: &Path) -> Value {
    let all = d.get("/api/library");
    all["folders"].as_array().unwrap().iter().find(|f| f["path"] == json!(path)).cloned().unwrap_or(Value::Null)
}

/// `/` with and without a session, the page's files, and the headers on pages, files and API answers.
#[test]
fn page_and_headers() {
    let d = Daemon::start("");
    let auth = d.bearer();

    // Without a session, `/` says how to get a login link.
    let r = d.raw("GET", "/", &[], None);
    assert_eq!(r.status, 401);
    assert_eq!(r.header("content-type"), Some("text/html; charset=utf-8"));
    assert!(r.body.contains("Run <code>szn ui</code> for a login link."), "{}", r.body);
    assert!(!r.body.contains("<script"), "{}", r.body);
    guarded(&r, "gate");

    // With the token or a session cookie: the page, which loads only its own script and style sheet.
    let r = d.raw("GET", "/", &[("Authorization", &auth)], None);
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("text/html; charset=utf-8"));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert!(r.body.contains(r#"<script src="/ui/app.js" defer></script>"#), "{}", r.body);
    assert!(r.body.contains(r#"<link rel="stylesheet" href="/ui/style.css">"#), "{}", r.body);
    guarded(&r, "/");
    let code = d.post("/api/ui/login", json!({}))["url"].as_str().unwrap().rsplit_once("t=").unwrap().1.to_owned();
    let r = d.raw("GET", &format!("/login?t={code}"), &[], None);
    assert_eq!(r.status, 303);
    guarded(&r, "login");
    let cookie = r.header("set-cookie").unwrap().split(';').next().unwrap().to_owned();
    let r = d.raw("GET", "/", &[("Cookie", &cookie)], None);
    assert_eq!(r.status, 200);
    // A used login link says so, as a page.
    let r = d.raw("GET", &format!("/login?t={code}"), &[], None);
    assert_eq!((r.status, r.header("content-type")), (403, Some("text/html; charset=utf-8")));
    assert!(r.body.contains("This login link was used already or has expired."), "{}", r.body);
    guarded(&r, "used login");

    // The page's files need no session (the login page uses the style sheet); other names are not found; the Host
    // check still applies.
    for (path, mime) in [
        ("/ui/app.js", "text/javascript; charset=utf-8"),
        ("/ui/style.css", "text/css; charset=utf-8"),
        ("/ui/icon.png", "image/png"),
    ] {
        let r = d.raw("GET", path, &[], None);
        assert_eq!((r.status, r.header("content-type")), (200, Some(mime)), "{path}");
        assert_eq!(r.header("cache-control"), Some("no-cache"), "{path}");
        guarded(&r, path);
    }
    assert!(d.raw("GET", "/ui/icon.png", &[], None).bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(d.raw("GET", "/ui/nope.js", &[], None).status, 404);
    assert_eq!(d.raw("GET", "/ui/../api/status", &[], None).status, 404, "the files are built in; no paths");
    assert_eq!(d.raw("GET", "/ui/app.js", &[("Host", "evil.example")], None).status, 421);
    assert_eq!(d.raw("POST", "/ui/app.js", &[], Some("")).status, 401, "only reads skip the session");

    // API answers carry the same headers, refusals included.
    let r = d.raw("GET", "/api/status", &[], None);
    assert_eq!(r.status, 401);
    guarded(&r, "refused status");
    let r = d.raw("GET", "/api/status", &[("Authorization", &auth)], None);
    assert_eq!((r.status, r.header("content-type")), (200, Some("application/json")));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    guarded(&r, "status");
    let s = r.json();
    for k in ["download_name", "download_extras", "download_embed_cover"] {
        assert!(s.get(k).is_some(), "{k}: {s}");
    }
    assert_eq!(s["download_embed_cover"], false);
    d.stop();
}

/// Pictures, text files, raw blobs, the release list and the fields the page reads, on a record whose names and files
/// are markup: a PNG cover, a "PNG" scan that is HTML, an SVG.
#[test]
fn pictures_texts_and_releases() {
    let d = Daemon::start("");
    let artist = "<b onmouseover=alert(2)>Velvet Lantern";
    let album = "<img src=x onerror=alert(1)>Tidewater \u{202e}Glass\u{202c} 🌊";
    let spec = RipSpec {
        artist: artist.into(),
        album: album.into(),
        layout: Layout::Tracks,
        codec: Codec::FlacInternal,
        ..sample_disc()
    };
    let lib = szn_sys::path::canonical(d.dir("lib")).unwrap();
    let rip = write_rip(&lib.join("Rip"), &spec).unwrap();
    let dir = rip.dir.clone();
    let png = hex::decode(PNG).unwrap();
    std::fs::write(dir.join("cover.png"), &png).unwrap();
    std::fs::create_dir_all(dir.join("Scans")).unwrap();
    std::fs::write(dir.join("Scans/fake.png"), b"<html><script>alert(3)</script></html>").unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(4)"/>"#;
    std::fs::write(dir.join("evil.svg"), svg).unwrap();

    // In a library folder that is not shared; imported and signed.
    d.post("/api/library/add", json!({ "path": lib, "shared": false }));
    let scanned = || {
        let f = folder(&d, &lib);
        !f["last_report"].is_null() && f["scanning"].is_null()
    };
    assert!(wait_for(SLOW, scanned).is_some(), "{}", folder(&d, &lib));
    let (id, v) = d.import(&dir);
    assert_eq!(v["state"], "ready", "{v}");
    let entry = d.post(&format!("/api/import/{id}/sign"), json!({}))["entry"].as_str().unwrap().to_owned();

    // The release page: which files the node holds, and the thumbnail.
    let page = d.get(&format!("/api/show/{entry}"));
    let rec = &page["records"][&entry];
    assert_eq!((rec["title"].as_str(), rec["artist"].as_str()), (Some(album), Some(artist)), "{rec}");
    let file = |path: &str| -> Value {
        rec["files"].as_array().unwrap().iter().find(|f| f["path"] == path).cloned().unwrap_or_else(|| {
            panic!("no {path} in {}", rec["files"]);
        })
    };
    let blob = |path: &str| file(path)["blob"].as_str().unwrap().to_owned();
    let (cover, fake, evil) = (blob("cover.png"), blob("Scans/fake.png"), blob("evil.svg"));
    let (log, cue) = (blob(rip.log.as_deref().unwrap()), blob(rip.cue.as_deref().unwrap()));
    assert_eq!(
        (file("cover.png")["role"].as_str(), file("Scans/fake.png")["role"].as_str()),
        (Some("cover"), Some("scan"))
    );
    assert_eq!(file("evil.svg")["role"], "other");
    for path in ["cover.png", "Scans/fake.png", "evil.svg", rip.log.as_deref().unwrap()] {
        assert_eq!(file(path)["held"], true, "{path}: in a library folder, shared or not");
    }
    let thumb = rec["thumb"].as_str().unwrap_or_else(|| panic!("no thumb: {rec}")).to_owned();

    // Pictures: JPEG and PNG by their bytes, from any library folder; nothing else, SVG included.
    let auth = d.bearer();
    let image = |hash: &str| d.raw("GET", &format!("/api/image/{hash}"), &[("Authorization", &auth)], None);
    let r = image(&cover);
    assert_eq!((r.status, r.header("content-type")), (200, Some("image/png")));
    assert_eq!(r.header("cache-control"), Some("private, max-age=31536000, immutable"));
    assert_eq!(r.bytes, png);
    guarded(&r, "cover");
    let r = image(&thumb);
    assert_eq!((r.status, r.header("content-type")), (200, Some("image/jpeg")), "{}", r.body);
    for (hash, what) in [(&fake, "HTML named .png"), (&evil, "SVG"), (&log, "log")] {
        let r = image(hash);
        assert_eq!(r.status, 415, "{what}: {}", r.body);
        assert_eq!(r.header("content-type"), Some("application/json"), "{what}");
        assert_eq!(r.json()["error"], "not a JPEG or PNG", "{what}");
        guarded(&r, what);
    }
    assert_eq!(image(&"0".repeat(64)).status, 404);
    assert_eq!(image("nothex").status, 400);
    assert_eq!(d.raw("GET", &format!("/api/image/{cover}"), &[], None).status, 401);

    // Text files as text, in JSON.
    let t = d.get(&format!("/api/text/{cue}"));
    let text = t["text"].as_str().unwrap();
    assert!(text.contains("TRACK 01 AUDIO") && text.contains(album), "{text}");
    assert_eq!(
        (t["size"].as_u64(), t["lossy"].as_bool()),
        (Some(file(rip.cue.as_deref().unwrap())["size"].as_u64().unwrap()), Some(false))
    );
    assert_eq!(d.get(&format!("/api/text/{evil}"))["text"], std::str::from_utf8(svg).unwrap());
    assert_eq!(d.get_refused(&format!("/api/text/{}", "0".repeat(64)), 400), "not held");

    // Raw blobs: only what peers may read (stored, or in shared folders); a picture with its type, anything else
    // as a download.
    let raw = |hash: &str| d.raw("GET", &format!("/api/blobs/{hash}"), &[("Authorization", &auth)], None);
    assert_ne!(raw(&evil).status, 200, "not shared yet");
    d.post("/api/library/add", json!({ "path": lib, "shared": true }));
    let r = raw(&evil);
    assert_eq!((r.status, r.header("content-type")), (200, Some("application/octet-stream")));
    assert_eq!(r.header("content-disposition"), Some("attachment"));
    assert_eq!(r.bytes, svg);
    guarded(&r, "svg blob");
    let r = raw(&fake);
    assert_eq!(
        (r.header("content-type"), r.header("content-disposition")),
        (Some("application/octet-stream"), Some("attachment"))
    );
    let r = raw(&cover);
    assert_eq!((r.header("content-type"), r.header("content-disposition")), (Some("image/png"), None));

    // The release list: one per version, the record `get` would use, with the facts the cards show.
    let r = d.raw("GET", "/api/releases", &[("Authorization", &auth)], None);
    assert_eq!(r.header("content-type"), Some("application/json"), "markup in names stays JSON data");
    guarded(&r, "releases");
    let all = r.json();
    assert_eq!((all["total"].as_u64(), all["next"].clone()), (Some(1), Value::Null), "{all}");
    let x = &all["releases"][0];
    assert_eq!(x["record"], entry.as_str());
    assert_eq!(x["version"], rec["version"]);
    assert_eq!(
        (x["title"].as_str(), x["artist"].as_str(), x["kind"].as_str()),
        (Some(album), Some(artist), Some("cd"))
    );
    assert_eq!(
        ["tracks", "held_tracks", "records"].map(|k| x[k].as_u64().unwrap()),
        [4, 4, 1],
        "the HTOA counts as a track: {x}"
    );
    assert_eq!(x["author"]["class"], "own");
    assert_eq!(x["thumb"], thumb.as_str());
    let me = d.get("/api/status")["identity"].as_str().unwrap().to_owned();
    let other = key_to_text(&TestIdentity::new(9).key(), KeyRole::Identity);
    let total = |q: &str| d.get(&format!("/api/releases?{q}"))["total"].as_u64().unwrap();
    assert_eq!(total("held=true"), 1);
    assert_eq!(total(&format!("by={me}")), 1);
    assert_eq!(total(&format!("by={other}")), 0);
    assert_eq!(total("sort=new&offset=0&limit=5"), 1);
    assert_eq!(d.get("/api/releases?offset=1")["releases"], json!([]));
    assert!(d.get_refused("/api/releases?nope=1", 400).contains("nope"));

    // Search hits carry the kind, date and thumbnail; key pages and follows the page's extra fields.
    let hits = d.get("/api/search?q=Tidewater");
    assert_eq!(hits[0]["entry"], entry.as_str(), "{hits}");
    assert_eq!((hits[0]["kind"].as_str(), hits[0]["thumb"].as_str()), (Some("cd"), Some(thumb.as_str())));
    assert!(hits[0].get("date").is_some(), "{hits}");
    let k = d.get(&format!("/api/key/{me}"));
    assert_eq!((k["local"].clone(), k["class"].clone(), k["records"].clone()), (json!(true), json!("own"), json!(1)));
    let k = d.get(&format!("/api/key/{other}"));
    assert_eq!(
        (k["local"].clone(), k["class"].clone(), k["records"].clone()),
        (json!(false), json!("unknown"), json!(0))
    );
    let f = d.get("/api/follows");
    assert_eq!(f["own"], json!({ "key": me, "trusts": [], "blocks": [] }), "{f}");

    // Fetching files and looking up tracks need the network.
    let msg = d.post_refused("/api/files/fetch", json!({ "record": entry }), 503);
    assert_eq!(msg, "the network is not running");
    d.post_refused("/api/lookup", json!({ "pcm_ids": [] }), 503);
    d.stop();
}
