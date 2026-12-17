//! Private groups across daemons on 127.0.0.1 (SPEC §13): founding, an invite used once, joining with a certificate,
//! members' nodes admitting each other, removal, and what a node outside the group (or in no group) sees.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::daemon::Daemon;
use common::wait_for;
use serde_json::{Value, json};
use szn_fixtures::{Codec, Layout, RipSpec, SECTOR, Signal, TrackSpec, sample_disc, write_rip};

/// How long joining, admitting or removal may take on a loaded machine (rounds run every 5 seconds).
const LONG: Duration = Duration::from_secs(120);

fn group(d: &Daemon, id: &str) -> Value {
    d.get(&format!("/api/groups/{id}"))
}

fn wait_group(d: &Daemon, id: &str, what: &str, cond: impl Fn(&Value) -> bool) -> Value {
    let mut v = Value::Null;
    let ok = wait_for(LONG, || {
        v = group(d, id);
        cond(&v)
    });
    assert!(ok.is_some(), "{what}: {v:#}");
    v
}

fn identity(d: &Daemon) -> String {
    d.get("/api/status")["identity"].as_str().unwrap().to_owned()
}

fn member<'a>(v: &'a Value, key: &str) -> &'a Value {
    v["members"].as_array().unwrap().iter().find(|m| m["key"] == key).unwrap_or_else(|| panic!("no {key}: {v:#}"))
}

/// Whether the node holds an entry (`GET /api/entries/{id}` answers).
fn holds(d: &Daemon, entry: &str) -> bool {
    d.raw("GET", &format!("/api/entries/{entry}"), &[("Authorization", &d.bearer())], None).status == 200
}

/// The founder `f` invites `m`, who joins; returns once each sees the other online.
fn joined(f: &Daemon, m: &Daemon, id: &str, name: &str) {
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": name }));
    m.post("/api/groups/join", json!({ "link": inv["link"] }));
    wait_group(m, id, "joins", |v| v["state"] == "joined");
    let (fk, mk) = (identity(f), identity(m));
    for (d, other) in [(f, &mk), (m, &fk)] {
        wait_group(d, id, "members online", |v| {
            v["members"].as_array().is_some_and(|l| l.iter().any(|x| x["key"] == other.as_str() && x["online"] == true))
        });
    }
}

/// Release rows of `GET /api/browse` with `show`.
fn releases(d: &Daemon, show: &str) -> Vec<Value> {
    d.get(&format!("/api/browse?kind=releases&show={show}"))["items"].as_array().cloned().unwrap_or_default()
}

/// The FLAC files below a folder.
fn flacs(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).fold(0, |n, p| {
        if p.is_dir() { n + flacs(&p) } else { n + usize::from(p.extension().is_some_and(|x| x == "flac")) }
    })
}

/// The public node's address with its peer ID.
fn p2p_addr(d: &Daemon) -> String {
    d.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned()
}

#[test]
fn invite_join_admit_remove() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let x = Daemon::start_net("");
    let (fk, ak) = (identity(&f), identity(&a));

    // Founding: the charter, the founder's node, the group folder (not shared publicly).
    let g = f.post("/api/groups", json!({ "name": "Band" }));
    let id = g["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (g["role"].as_str(), g["state"].as_str(), g["members"].as_u64()),
        (Some("founder"), Some("joined"), Some(1))
    );
    let folder = PathBuf::from(g["folder"].as_str().unwrap());
    assert!(folder.ends_with("Groups/Band") && folder.is_dir(), "{folder:?}");
    assert!(f.data.join("groups").join(&id).join("net/node.key").exists());
    let lib = f.get("/api/library");
    let root = lib["folders"].as_array().unwrap().iter().find(|r| r["path"] == g["folder"]).unwrap();
    assert_eq!(root["shared"], false, "{root}");

    // One invite, for one person.
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    let link = inv["link"].as_str().unwrap().to_owned();
    assert_eq!(inv["state"], "open");
    assert!(link.starts_with("sazanami://join/"), "{link}");

    // Joining: at once `joining`, then `joined` once the founder's node signed the certificate.
    let j = a.post("/api/groups/join", json!({ "link": link }));
    assert_eq!((j["state"].as_str(), j["role"].as_str()), (Some("joining"), Some("member")));
    assert!(j["expires_ms"].as_u64().is_some());
    let ga = wait_group(&a, &id, "A joins", |v| v["state"] == "joined");
    assert_eq!(ga["name"], "Band");
    assert_eq!(ga["founder"]["key"], fk.as_str());
    // Both nodes admit each other: each sees the other online.
    for (d, other) in [(&f, &ak), (&a, &fk)] {
        wait_group(d, &id, "members online", |v| {
            v["members"].as_array().is_some_and(|m| m.len() == 2) && member(v, other)["online"] == true
        });
    }
    let gf = group(&f, &id);
    assert_eq!(member(&gf, &ak)["name"], "Alice", "the certificate's name");
    assert_eq!(member(&gf, &fk)["role"], "founder");
    assert_eq!(gf["invites"][0]["state"], "used");
    assert_eq!(gf["invites"][0]["used_by"]["key"], ak.as_str());
    assert!(gf["invites"][0]["link"].is_null());

    // Only the founder invites; the founder cannot leave.
    let e = a.post_refused(&format!("/api/groups/{id}/invite"), json!({}), 400);
    assert!(e.contains("only the founder"), "{e}");
    let e = f.post_refused(&format!("/api/groups/{id}/leave"), json!({}), 400);
    assert!(e.contains("cannot leave"), "{e}");

    // The invite again, from someone else: refused as used.
    let jx = x.post("/api/groups/join", json!({ "link": link }));
    assert_eq!(jx["state"], "joining");
    let gx = wait_group(&x, &id, "X refused", |v| v["state"] == "refused");
    assert_eq!(gx["error"], "used");
    assert_eq!(group(&f, &id)["members"].as_array().unwrap().len(), 2);
    // Refused, its node stops; the same link cannot be joined twice on a node.
    wait_group(&x, &id, "X's node stops", |v| v["net"].is_null());
    let e = x.post_refused("/api/groups/join", json!({ "link": link }), 400);
    assert!(e.contains("already"), "{e}");

    // Removal: the founder revokes the certificate; the member's node learns it when it next asks to be admitted.
    let m = f.post(&format!("/api/groups/{id}/remove"), json!({ "key": ak }));
    assert_eq!((m["state"].as_str(), m["online"].as_bool()), (Some("removed"), Some(false)));
    let ga = wait_group(&a, &id, "A removed", |v| v["state"] == "removed");
    assert_eq!(member(&ga, &ak)["state"], "removed", "A holds the revocation");
    wait_group(&a, &id, "A's node stops", |v| v["net"].is_null());
    let gf = wait_group(&f, &id, "F no longer connected to A", |v| {
        v["net"]["connected"].as_array().is_some_and(|c| c.is_empty())
    });
    assert_eq!(member(&gf, &ak)["online"], false);
    assert_eq!(gf["online"], 1);
    // Its node is not started again.
    let e = a.post_refused(&format!("/api/groups/{id}/sync"), json!({}), 400);
    assert!(e.contains("not running"), "{e}");

    // Leaving: the group and its node's folder go; the group folder stays.
    let ga = group(&a, &id);
    let a_folder = PathBuf::from(ga["folder"].as_str().unwrap());
    assert_eq!(a.post(&format!("/api/groups/{id}/leave"), json!({})), json!({ "left": id }));
    assert_eq!(a.get("/api/groups"), json!({ "groups": [] }));
    assert!(!a.data.join("groups").join(&id).exists());
    assert!(a_folder.is_dir());
}

#[test]
fn public_nodes_never_see_groups() {
    let f = Daemon::start_net("");
    let p = Daemon::start_net("");
    let g = f.post("/api/groups", json!({ "name": "Quiet" }));
    let id = g["id"].as_str().unwrap().to_owned();
    // A node in no group runs no group node and lists none.
    assert_eq!(p.get("/api/groups"), json!({ "groups": [] }));
    assert_eq!(p.get("/api/status")["groups"], json!([]));
    assert!(!p.data.join("groups").exists());
    // P follows F and syncs F's public feed: none of the group's entries come.
    p.post("/api/peers/connect", json!({ "addr": p2p_addr(&f) }));
    p.post("/api/follow", json!({ "key": identity(&f) }));
    let s = p.post("/api/sync", json!({}));
    assert_eq!(s["groups"], json!([]));
    let got = wait_for(LONG, || {
        let s = p.post("/api/sync", json!({}));
        s["peers"].as_array().is_some_and(|l| l.iter().any(|x| x.get("error").is_none()))
    });
    assert!(got.is_some(), "P syncs with F");
    p.get_refused(&format!("/api/entries/{id}"), 400);
    // F's group entries are all in F's store, none of them public.
    let gf = group(&f, &id);
    assert_eq!(gf["members"].as_array().unwrap().len(), 1);
    assert_eq!(f.get(&format!("/api/entries/{id}"))["type"], "group");
}

#[test]
fn group_records_stay_in_the_group() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let p = Daemon::start_net("");
    // F's public profile: its name goes into F's `peer` entry in the group.
    let profile = f.post("/api/profile", json!({ "name": "Fay" }))["entry"].as_str().unwrap().to_owned();
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    joined(&f, &a, &id, "Alice");
    let band = json!({ "id": id, "name": "Band" });
    let (fk, ak) = (identity(&f), identity(&a));
    // P follows F on the public network.
    p.post("/api/peers/connect", json!({ "addr": p2p_addr(&f) }));
    p.post("/api/follow", json!({ "key": identity(&f) }));

    // F signs a release for the group.
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&f.dir("rips").join("Album"), &spec).unwrap();
    let (imp, v) = f.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let s = f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }));
    assert_eq!(s["group"], band, "{s}");
    let entry = s["entry"].as_str().unwrap().to_owned();
    assert_eq!(f.get(&format!("/api/entries/{entry}"))["group"], band);
    assert_eq!(group(&f, &id)["records"], 1);
    // Its page says whom F's node can serve it to: no one while no library folder holds it; the group once its
    // folder is shared with the group.
    let reach = || f.get(&format!("/api/release/{entry}"))["reach"].clone();
    assert_eq!(reach(), json!({ "public": false, "groups": [] }));
    f.post("/api/library/add", json!({ "path": f.dir("rips"), "shared": false, "groups": [id] }));
    let shared = json!({ "public": false, "groups": [band] });
    assert!(wait_for(LONG, || reach() == shared).is_some(), "{}", reach());

    // A gets the record from the group's node and browses it with its group.
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);
    let all = releases(&a, "");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!((&all[0]["record"], &all[0]["groups"]), (&json!(entry), &json!([band])));
    assert_eq!(releases(&a, &format!("group:{id}")).len(), 1);
    assert_eq!(releases(&a, &format!("public,group:{id}")).len(), 1);
    assert!(releases(&a, "public").is_empty());
    // An unsigned release in A's library comes from neither: `unsigned` keeps it, and only it.
    let hum = vec![TrackSpec::new("Hum", 120 * SECTOR, Signal::Tone { hz: 220.0, level: 0.3 })];
    let loose = RipSpec { album: "Loose".into(), htoa: None, tracks: hum, ..spec.clone() };
    write_rip(&a.dir("loose").join("Loose"), &loose).unwrap();
    a.post("/api/library/add", json!({ "path": a.dir("loose"), "shared": false, "groups": [] }));
    assert!(wait_for(LONG, || releases(&a, "").len() == 2).is_some(), "{:?}", releases(&a, ""));
    let classes = |show: &str| -> Vec<String> {
        let mut v: Vec<String> = releases(&a, show).iter().map(|r| r["class"].as_str().unwrap().to_owned()).collect();
        v.sort();
        v
    };
    assert_eq!(classes("unsigned"), ["local"]);
    assert!(classes("public").is_empty());
    assert_eq!(classes(&format!("public,group:{id}")), ["net"]);
    assert_eq!(classes(&format!("unsigned,group:{id}")), ["local", "net"]);
    assert_eq!(classes(&format!("net,own,unsigned,group:{id}")), ["net"], "the classes still apply");
    let e = a.get_refused("/api/browse?kind=releases&show=group:abc", 400);
    assert!(e.contains("is not group:"), "{e}");
    let page = a.get(&format!("/api/release/{}", all[0]["id"].as_str().unwrap()));
    assert_eq!((&page["group"], &page["groups"]), (&band, &json!([band])), "{page}");
    assert_eq!(a.get(&format!("/api/entries/{entry}"))["group"], band);
    // Its tracks carry the group, in lists and on the release page.
    let tracks = a.get(&format!("/api/browse?kind=tracks&show=group:{id}"))["items"].clone();
    let tracks = tracks.as_array().unwrap();
    assert!(!tracks.is_empty() && tracks.iter().all(|t| t["groups"] == json!([band])), "{tracks:#?}");
    let on_page = page["discs"][0]["tracks"][0].clone();
    assert_eq!(on_page["groups"], json!([band]), "{on_page}");

    // F, a member A does not follow, is a user of A's library by default, named as the group knows them, with the
    // group; `public` and `group:` keep users as they keep releases.
    let users = |show: &str| -> Vec<String> {
        let v = a.get(&format!("/api/browse?kind=users&show={show}"));
        let mut keys: Vec<String> =
            v["items"].as_array().unwrap().iter().map(|u| u["key"].as_str().unwrap().to_owned()).collect();
        keys.sort();
        keys
    };
    let list = a.get("/api/browse?kind=users")["items"].clone();
    let fay = list.as_array().unwrap().iter().find(|u| u["key"] == fk.as_str());
    let fay = fay.unwrap_or_else(|| panic!("F is not listed: {list:#}"));
    assert_eq!((&fay["name"], &fay["class"], &fay["groups"]), (&json!("Fay"), &json!("other"), &json!([band])));
    let mut both = vec![ak.clone(), fk.clone()];
    both.sort();
    assert_eq!(users(""), both);
    assert_eq!(users(&format!("group:{id}")), both);
    assert_eq!(users("public"), vec![ak.clone()]);
    assert_eq!(users(&format!("public,group:{id}")), both);
    assert!(users("unsigned").is_empty());
    // Leaving members out by `class` hides F.
    assert_eq!(a.get("/api/browse?kind=users&class=own,followed")["total"], 1);
    // The signer is named, with the group, wherever its record shows.
    let named = |x: &Value| (x["name"].clone(), x["groups"].clone());
    let fay_in_band = (json!("Fay"), json!([band]));
    let show = a.get(&format!("/api/show/{entry}"));
    assert_eq!(named(&show["records"][&entry]["author"]), fay_in_band, "{show:#}");
    assert_eq!(show["records"][&entry]["group"], band);
    let title = all[0]["title"].as_str().unwrap();
    let hits = a.get(&format!("/api/search?q={}", title.replace(' ', "%20")));
    let hit = hits.as_array().unwrap().iter().find(|h| h["entry"] == entry.as_str());
    assert_eq!(hit.map(|h| named(&h["author"])), Some(fay_in_band.clone()), "{hits:#}");
    assert_eq!(named(&a.get(&format!("/api/entries/{entry}"))["author"]), fay_in_band);
    assert_eq!(named(&a.get(&format!("/api/key/{fk}"))), fay_in_band);
    assert_eq!(named(&page["signer"]), fay_in_band, "{page}");

    // Notes about the record are signed for the group; a public one is refused.
    let e = a.post_refused("/api/note", json!({ "target": entry, "kind": "comment", "text": "x" }), 400);
    assert!(e.contains("is a record of the group Band"), "{e}");
    let n = a.post("/api/note", json!({ "target": entry, "kind": "comment", "text": "Lovely", "group": id }));
    assert_eq!(n["group"], band);
    let note = n["entry"].as_str().unwrap().to_owned();
    assert!(wait_for(LONG, || holds(&f, &note)).is_some(), "F gets A's note");
    assert_eq!(f.get(&format!("/api/entries/{note}"))["group"], band);
    let notes = f.get(&format!("/api/show/{entry}"))["notes"].clone();
    let by = notes.as_array().unwrap().iter().find(|n| n["id"] == note.as_str()).map(|n| named(&n["author"]));
    assert_eq!(by, Some((json!("Alice"), json!([band]))), "{notes:#}");
    // The charter cannot be retracted.
    let e = f.post_refused("/api/retract", json!({ "entry": id }), 400);
    assert!(e.contains("cannot be retracted"), "{e}");

    // P syncs F's public feed: the profile comes, nothing of the group does.
    assert!(
        wait_for(LONG, || {
            p.post("/api/sync", json!({}));
            holds(&p, &profile)
        })
        .is_some(),
        "P gets F's profile"
    );
    for x in [&id, &entry, &note] {
        assert!(!holds(&p, x), "P holds {x}");
    }
    assert!(releases(&p, "").is_empty());
    assert_eq!(p.get("/api/groups"), json!({ "groups": [] }));

    // F retracts the record in the group: A no longer shows it.
    let r = f.post("/api/retract", json!({ "entry": entry }));
    assert_eq!(r["group"], band);
    wait_group(&a, &id, "the retract reaches A", |v| v["records"] == 0);
    assert_eq!(classes(""), ["local"], "A's own folder only");
}

#[test]
fn group_download_lands_in_the_group_folder() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    joined(&f, &a, &id, "Alice");
    let band = json!({ "id": id, "name": "Band" });
    // A trusts F: a public record of F's that A holds in a public folder would be announced.
    a.post("/api/trust", json!({ "key": identity(&f) }));

    // F's rips folder is shared with the group only; F signs the album in it for the group.
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    let lib = f.post("/api/library/add", json!({ "path": rips, "groups": ["band"], "scan": false }));
    assert_eq!((&lib["shared"], &lib["groups"], &lib["added"]), (&json!(false), &json!([id]), &json!(true)), "{lib}");
    f.post("/api/library/scan", json!({ "path": rips }));
    let rows = f.get("/api/library")["folders"].clone();
    let row = rows.as_array().unwrap().iter().find(|r| r["path"] == lib["path"]).cloned().unwrap_or_default();
    assert_eq!((&row["shared"], &row["groups"]), (&json!(false), &json!([id])), "{rows:#}");
    let (imp, v) = f.import(&rip.dir);
    let w = &v["shared_with"];
    assert_eq!((&w["public"], &w["groups"], &w["folder"]), (&json!(false), &json!([id]), &row["path"]), "{v}");
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();

    // A downloads it from F's group node, into A's group folder; another folder is refused.
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);
    let e = a.post_refused("/api/get", json!({ "target": entry, "to": a.dir("elsewhere") }), 400);
    assert!(e.contains("group's folder"), "{e}");
    let folder = group(&a, &id)["folder"].as_str().unwrap().to_owned();
    let job = a.post("/api/get", json!({ "target": entry }));
    assert_eq!(job["group"], band, "{job}");
    assert!(job["out_dir"].as_str().is_some_and(|o| o.starts_with(&folder)), "{job} not in {folder}");
    let mut d = Value::Null;
    let done = wait_for(LONG, || {
        let list = a.get("/api/downloads")["downloads"].clone();
        d = list.as_array().unwrap().iter().find(|x| x["id"] == job["id"]).cloned().unwrap_or_default();
        matches!(d["state"].as_str(), Some("done" | "failed"))
    });
    assert!(done.is_some() && d["state"] == "done", "{d:#}");
    assert_eq!(d["group"], band);
    let out = PathBuf::from(d["output"].as_str().unwrap());
    assert!(out.starts_with(&folder), "{out:?} not in {folder}");
    assert!(flacs(&out) >= spec.tracks.len(), "{out:?}");
    // F uploaded it from its group node: the row says so.
    let up = f.get("/api/uploads")["uploads"].clone();
    assert!(
        up.as_array()
            .unwrap()
            .iter()
            .any(|u| u["group"] == band && u["id"].as_str().is_some_and(|i| i.starts_with(&id))),
        "{up:#}"
    );

    // A's group folder is shared with the group only, and A's public node announces nothing of the record.
    let rows = a.get("/api/library")["folders"].clone();
    let row = rows.as_array().unwrap().iter().find(|r| r["path"] == folder.as_str()).cloned().unwrap_or_default();
    assert_eq!((&row["shared"], &row["groups"]), (&json!(false), &json!([id])), "{rows:#}");
    let store = szn_store::Store::open(&a.data.join("store.sqlite")).unwrap();
    let version = store.visible_releases().unwrap().into_iter().find(|v| v.entry.to_hex() == entry).unwrap().version;
    let ann = szn_model::AnnounceSource::announces(&store).unwrap();
    assert!(!ann.iter().any(|x| matches!(x, szn_model::Announce::Version { id, .. } if *id == version)), "{ann:?}");
}

/// A member signs a release for the group from a folder it does not share with the group (signing changes no
/// sharing): its group node answers `Have` without the tracks. The other member's download says why it waits
/// (`not_held`), never counts past its total, and goes on by itself once the folder is shared with the group.
#[test]
fn group_download_waits_for_a_shared_folder() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    joined(&f, &a, &id, "Alice");
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    let lib = f.post("/api/library/add", json!({ "path": rips, "shared": false, "groups": [], "scan": false }));
    assert_eq!((&lib["shared"], &lib["groups"]), (&json!(false), &json!([])), "{lib}");
    f.post("/api/library/scan", json!({ "path": rips }));
    let (imp, v) = f.import(&rip.dir);
    assert_eq!(v["shared_with"]["groups"], json!([]), "{v}");
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();

    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);
    let job = a.post("/api/get", json!({ "target": entry }));
    let job_of = || {
        let list = a.get("/api/downloads")["downloads"].clone();
        let d = list.as_array().unwrap().iter().find(|x| x["id"] == job["id"]).cloned().unwrap_or_default();
        assert!(d["bytes_done"].as_u64() <= d["bytes_total"].as_u64(), "{d:#}");
        d
    };
    let mut d = Value::Null;
    let waits = wait_for(LONG, || {
        d = job_of();
        d["waiting"] == "not_held"
    });
    assert!(waits.is_some(), "{d:#}");
    assert_eq!(d["state"], "running", "{d:#}");

    // F shares the folder with the group: A's download finishes without being touched.
    let ch = f.post("/api/library/add", json!({ "path": rips, "groups": [id] }));
    assert_eq!(ch["changed"], true, "{ch}");
    let done = wait_for(LONG, || {
        d = job_of();
        matches!(d["state"].as_str(), Some("done" | "failed"))
    });
    assert!(done.is_some() && d["state"] == "done", "{d:#}");
    assert_eq!((&d["bytes_done"], &d["waiting"]), (&d["bytes_total"], &Value::Null), "{d:#}");
    assert!(flacs(&PathBuf::from(d["output"].as_str().unwrap())) >= spec.tracks.len());
}

#[test]
fn removal_spreads_to_members() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let b = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Choir" }))["id"].as_str().unwrap().to_owned();
    joined(&f, &a, &id, "Alice");
    joined(&f, &b, &id, "Bob");
    let (ak, bk) = (identity(&a), identity(&b));
    // A and B admit each other too.
    for (d, other) in [(&a, &bk), (&b, &ak)] {
        wait_group(d, &id, "members online", |v| {
            v["members"].as_array().is_some_and(|l| l.len() == 3) && member(v, other)["online"] == true
        });
    }
    let a_peer = group(&a, &id)["net"]["peer"].as_str().unwrap().to_owned();
    // F signs a record for the group; A gets it.
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&f.dir("rips").join("Album"), &spec).unwrap();
    let (imp, _) = f.import(&rip.dir);
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);
    // B lists A as a user, a member of the group, named as the group knows them.
    let choir = json!([{ "id": id, "name": "Choir" }]);
    let user = |d: &Daemon, key: &str| -> Option<Value> {
        let v = d.get("/api/browse?kind=users");
        v["items"].as_array().unwrap().iter().find(|u| u["key"] == key).cloned()
    };
    let ua = user(&b, &ak).expect("B lists A");
    assert_eq!((&ua["name"], &ua["groups"]), (&json!("Alice"), &choir), "{ua}");

    // F removes A: B learns it from F and closes A's connections; A learns it and its node stops.
    f.post(&format!("/api/groups/{id}/remove"), json!({ "key": ak }));
    let gb = wait_group(&b, &id, "B holds the revocation", |v| member(v, &ak)["state"] == "removed");
    // A, no longer a member, is no longer one of B's users, nor named or shown with the group.
    assert_eq!(user(&b, &ak), None);
    let ka = b.get(&format!("/api/key/{ak}"));
    assert!(ka["name"].is_null() && ka["groups"].as_array().is_none_or(Vec::is_empty), "{ka}");
    assert_eq!(member(&gb, &ak)["online"], false);
    wait_group(&b, &id, "B no longer connected to A", |v| {
        v["net"]["connected"].as_array().is_some_and(|c| !c.iter().any(|x| x["peer"] == a_peer.as_str()))
    });
    wait_group(&a, &id, "A removed", |v| v["state"] == "removed" && v["net"].is_null());
    // A keeps what it has: the record, the group's entries and its folder.
    assert!(holds(&a, &entry));
    assert_eq!(group(&a, &id)["records"], 1);
    // B still admits F, and F B.
    for (d, other) in [(&b, identity(&f)), (&f, bk.clone())] {
        wait_group(d, &id, "F and B online", |v| member(v, &other)["online"] == true);
    }
}

/// The group node's direct listen addresses (relayed ones left out).
fn group_listen(d: &Daemon, id: &str) -> Vec<String> {
    let mut l: Vec<String> = group(d, id)["net"]["listen"]
        .as_array()
        .map(|l| {
            l.iter().filter_map(|a| a.as_str()).filter(|a| !a.contains("p2p-circuit")).map(str::to_owned).collect()
        })
        .unwrap_or_default();
    l.sort();
    l
}

#[test]
fn group_nodes_keep_their_ports() {
    // On every interface, as by default: listeners there report their ports a moment after the node starts.
    let mut f = Daemon::start_net_on("/ip4/0.0.0.0/tcp/0", "");
    let a = Daemon::start_net("");
    let g = f.post("/api/groups", json!({ "name": "Ports" }));
    let id = g["id"].as_str().unwrap().to_owned();
    joined(&f, &a, &id, "A");
    let before = group_listen(&f, &id);
    assert!(!before.is_empty(), "the founder's group node listens: {:#}", group(&f, &id));
    // The kept ports are written once the listeners report them.
    let file = std::fs::read_dir(f.data.join("groups")).unwrap().flatten().next().unwrap().path().join("net/listen");
    let kept =
        wait_for(LONG, || std::fs::read_to_string(&file).is_ok_and(|t| t.contains("/tcp/") && !t.contains("/tcp/0\n")));
    assert!(kept.is_some(), "{} keeps a port: {:?}", file.display(), std::fs::read_to_string(&file));
    // After a restart the founder's group node listens on the same ports, and A's node, which knows only those from
    // the founder's `peer` entry, finds it again.
    f.restart();
    let after =
        wait_group(&f, &id, "the group node listens", |v| v["net"]["listen"].as_array().is_some_and(|l| !l.is_empty()));
    assert_eq!(group_listen(&f, &id), before, "{after:#}");
    let fk = identity(&f);
    wait_group(&a, &id, "A sees the founder online again", |v| {
        v["members"].as_array().is_some_and(|l| l.iter().any(|x| x["key"] == fk.as_str() && x["online"] == true))
    });
}
