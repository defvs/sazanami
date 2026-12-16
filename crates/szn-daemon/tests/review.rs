//! Tag editing in the import review (SPEC §12): fixes go into the record's tags snapshot and, with the setting
//! `write_tag_fixes` (on by default), into the files, without changing their audio; ZIP releases; files whose
//! format takes no tags; edits of an own record. A daemon run in this process on synthetic rips of a fictional
//! release (`szn_fixtures`, written by this workspace's FLAC encoder: no external tool).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use common::daemon::Daemon;
use serde_json::{Value, json};
use szn_audio::Analyzer;
use szn_audio::flacmeta::{self, Keep};
use szn_fixtures::{Codec, Layout, Rip, RipSpec, sample_disc, write_rip, zip_dir};
use szn_model::{AudioAnalyzer, FileRef, TagsSnapshot, TrackSlice};

const ALBUM: &str = "Tidewater Glass";

/// The sample disc (an HTOA and three tracks) as a fictional release with an EAC log and a cue.
fn cd(layout: Layout) -> RipSpec {
    RipSpec {
        artist: "Velvet Lantern Ensemble".into(),
        album: ALBUM.into(),
        layout,
        codec: Codec::FlacInternal,
        ..sample_disc()
    }
}

/// The same tracks as a store download: no log, no cue, no HTOA.
fn digital() -> RipSpec {
    RipSpec { log: None, cue: false, htoa: None, ..cd(Layout::Tracks) }
}

/// BLAKE3 of every file below `dir` (hidden ones too), by relative path.
fn hashes(dir: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, rel: &str, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = format!("{rel}{}", e.file_name().to_string_lossy());
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &format!("{name}/"), out);
            } else {
                out.insert(name, blake3::hash(&std::fs::read(e.path()).unwrap()).to_hex().to_string());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out
}

/// A file's tags as `NAME=value`.
fn tags_of(f: &FileRef) -> Vec<String> {
    let t = szn_audio::analyzer::read_tags(&Analyzer::default(), f).unwrap();
    t.file.comments.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect()
}

/// The PCM hash of a file holding one track.
fn pcm_of(f: &FileRef) -> String {
    let whole = [TrackSlice { start: 0, end: None, cd: false, ar_position: None }];
    Analyzer::default().analyze(f, &whole).unwrap().tracks[0].pcm_id.to_hex()
}

/// The review's PCM hash of each track file, by release path.
fn review_pcm(v: &Value) -> BTreeMap<String, String> {
    v["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["file"].as_str().unwrap().to_owned(), t["pcm_id"].as_str().unwrap().to_owned()))
        .collect()
}

/// The tags snapshot a signed record carries, by path, as `NAME=value`.
fn record_tags(d: &Daemon, entry: &str) -> BTreeMap<String, Vec<String>> {
    let e = d.get(&format!("/api/entries/{entry}"));
    let files = e["body"]["files"].as_array().unwrap();
    let blob = files.iter().find(|f| f["role"] == "tags").unwrap()["blob"].as_str().unwrap().to_owned();
    let r = d.raw("GET", &format!("/api/blobs/{blob}"), &[("Authorization", &d.bearer())], None);
    assert_eq!(r.status, 200, "{}", r.body);
    let snap = TagsSnapshot::from_cbor(&r.bytes).unwrap();
    snap.files
        .iter()
        .map(|f| {
            let c = f.comments.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect();
            (f.path.clone().unwrap(), c)
        })
        .collect()
}

/// A review tag list with `name` set to `value` where it is.
fn with(list: &Value, name: &str, value: &str) -> Value {
    let mut l = list.as_array().unwrap().clone();
    let t = l.iter_mut().find(|t| t["name"].as_str().unwrap().eq_ignore_ascii_case(name)).unwrap();
    t["value"] = json!(value);
    json!(l)
}

/// The review's tags answer for the file of track `n`.
fn file_of_track(t: &Value, n: u32) -> Value {
    t["files"].as_array().unwrap().iter().find(|f| f["n"] == n).unwrap().clone()
}

/// The record track `n` of disc 1.
fn record_track(d: &Daemon, entry: &str, n: u32) -> Value {
    let e = d.get(&format!("/api/entries/{entry}"));
    e["body"]["discs"][0]["tracks"].as_array().unwrap().iter().find(|t| t["n"] == n).unwrap().clone()
}

fn strings(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_owned()).collect();
    out.sort();
    out
}

/// With the setting on (the default): one title fixed and a genre set on every track go into the files and the
/// record; the audio, the log and the cue stay as they were. Then the record is edited: the import of its folder is
/// filled from it and signs a record superseding it, and the library keeps one entry for the version.
#[test]
fn fixes_go_into_the_record_and_the_files() {
    let d = Daemon::start("");
    let lib = szn_sys::path::canonical(d.dir("lib")).unwrap();
    d.post("/api/library/add", json!({ "path": lib, "shared": false, "scan": false }));
    let rip = write_rip(&lib.join(ALBUM), &cd(Layout::Tracks)).unwrap();
    let before = hashes(&rip.dir);

    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!((v["edit"].clone(), v["supersedes"].clone()), (json!(false), Value::Null));
    let t = d.get(&format!("/api/import/{id}/tags"));
    assert_eq!(t["write_tag_fixes"], true);
    let files = t["files"].as_array().unwrap();
    assert_eq!(files.len(), rip.audio.len());
    for f in files {
        let got = (&f["format"], &f["writable"], &f["why"], &f["edited"], &f["image"]);
        assert_eq!(got, (&json!("FLAC"), &json!(true), &Value::Null, &json!(false), &json!(false)), "{f}");
        assert_eq!(f["tracks"], json!([{ "disc": 1, "n": f["n"] }]));
    }
    let one = file_of_track(&t, 1);
    let path1 = one["path"].as_str().unwrap().to_owned();
    assert!(one["tags"].as_array().unwrap().contains(&json!({ "name": "TITLE", "value": "Noise" })), "{one}");

    let fix = json!({
        "files": [{ "path": path1, "tags": with(&one["tags"], "TITLE", "Noise (Remastered)") }],
        "all": { "name": "GENRE", "value": "Ambient" },
    });
    let t = d.post(&format!("/api/import/{id}/tags"), fix);
    assert!(t["files"].as_array().unwrap().iter().all(|f| f["edited"] == true), "{t}");
    assert_eq!(d.get(&format!("/api/import/{id}/tags")), t, "held in the import");
    let v = d.get(&format!("/api/import/{id}"));
    assert_eq!(strings(&v["edited_tags"]).len(), rip.audio.len());
    let title1 =
        v["release"]["discs"][0]["tracks"].as_array().unwrap().iter().find(|t| t["n"] == 1).unwrap()["title"].clone();
    assert_eq!(title1, "Noise (Remastered)", "the track title follows its tag");
    assert_eq!(hashes(&rip.dir), before, "nothing is written before signing");
    let pcm = review_pcm(&v);

    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    let entry = s["entry"].as_str().unwrap().to_owned();
    let mut audio = rip.audio.clone();
    audio.sort();
    assert_eq!(strings(&s["rewritten"]), audio);

    // The files carry the fixes, with the same audio; the log and the cue are untouched; no temporary file is left.
    let after = hashes(&rip.dir);
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>());
    for (name, h) in &after {
        assert_eq!(h == &before[name], !audio.contains(name), "{name}");
    }
    for name in &audio {
        let f = FileRef::Path(rip.dir.join(name));
        let tags = tags_of(&f);
        assert!(tags.contains(&"GENRE=Ambient".to_owned()), "{name}: {tags:?}");
        assert_eq!(tags.contains(&"TITLE=Noise (Remastered)".to_owned()), *name == path1, "{name}: {tags:?}");
        assert_eq!(pcm_of(&f), pcm[name], "{name}: the audio is the same");
    }
    // The record carries them too, and the new files' `orig`.
    let rt = record_tags(&d, &entry);
    assert!(rt.values().all(|c| c.contains(&"GENRE=Ambient".to_owned())), "{rt:?}");
    assert!(rt[&path1].contains(&"TITLE=Noise (Remastered)".to_owned()));
    let t1 = record_track(&d, &entry, 1);
    assert_eq!(t1["title"], "Noise (Remastered)");
    assert_eq!(t1["orig"]["blake3"].as_str(), Some(after[&path1].as_str()));

    // Editing the record.
    let e = d.post("/api/import", json!({ "record": entry }))["id"].as_u64().unwrap();
    let ev = d.wait_import(e);
    assert_eq!(ev["state"], "ready", "{ev}");
    assert_eq!((ev["edit"].clone(), ev["supersedes"].clone()), (json!(true), json!(entry)));
    assert_eq!(ev["path"], json!(rip.dir));
    assert_eq!(ev["release"]["supersedes"], json!(entry));
    assert_eq!(ev["edited_tags"], json!([]), "the files carry the record's tags");
    let et = d.get(&format!("/api/import/{e}/tags"));
    assert!(
        file_of_track(&et, 1)["tags"]
            .as_array()
            .unwrap()
            .contains(&json!({ "name": "TITLE", "value": "Noise (Remastered)" }))
    );
    d.post(&format!("/api/import/{e}/tags"), json!({ "all": { "name": "COMMENT", "value": "Second edition" } }));
    let s2 = d.post(&format!("/api/import/{e}/sign"), json!({}));
    let entry2 = s2["entry"].as_str().unwrap().to_owned();
    assert_ne!(entry2, entry);
    assert_eq!(s2["version"], s["version"]);
    assert_eq!(strings(&s2["rewritten"]), audio);
    assert_eq!(record_track(&d, &entry2, 1)["title"], "Noise (Remastered)", "kept from the record");
    assert!(record_tags(&d, &entry2)[&path1].contains(&"COMMENT=Second edition".to_owned()));
    let page = d.get(&format!("/api/show/{entry}"));
    assert_eq!(page["records"][&entry]["superseded_by"], json!([entry2]), "{}", page["records"]);
    let rel = d.get("/api/releases");
    assert_eq!(rel["total"], 1, "{rel}");
    assert_eq!(rel["releases"][0]["record"], json!(entry2));
    d.stop();
}

/// With the setting off: the record takes the fixes, the files stay byte for byte as they were.
#[test]
fn fixes_go_into_the_record_only_when_the_setting_is_off() {
    let d = Daemon::start("write_tag_fixes = false\n");
    let rip = write_rip(&d.dir("rips").join(ALBUM), &cd(Layout::Tracks)).unwrap();
    let before = hashes(&rip.dir);
    let (id, _) = d.import(&rip.dir);
    let t = d.post(
        &format!("/api/import/{id}/tags"),
        json!({ "all": { "name": "ALBUM", "value": "Tidewater Glass (Deluxe)" } }),
    );
    assert_eq!(t["write_tag_fixes"], false);
    assert_eq!(d.get(&format!("/api/import/{id}"))["release"]["title"], "Tidewater Glass (Deluxe)", "follows the tag");
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert_eq!(s["rewritten"], json!([]));
    assert_eq!(hashes(&rip.dir), before, "the files are untouched");
    let rt = record_tags(&d, s["entry"].as_str().unwrap());
    assert_eq!(rt.len(), rip.audio.len());
    assert!(rt.values().all(|c| c.contains(&"ALBUM=Tidewater Glass (Deluxe)".to_owned())), "{rt:?}");
    d.stop();
}

/// The setting changed through `POST /api/settings` holds at once: a daemon started with it on and turned off before
/// signing leaves the files as they were.
#[test]
fn the_setting_changes_without_a_restart() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join(ALBUM), &cd(Layout::Tracks)).unwrap();
    let before = hashes(&rip.dir);
    let (id, _) = d.import(&rip.dir);
    let fix = json!({ "all": { "name": "GENRE", "value": "Ambient" } });
    assert_eq!(d.post(&format!("/api/import/{id}/tags"), fix.clone())["write_tag_fixes"], true);
    d.post("/api/settings", json!({ "write_tag_fixes": false }));
    assert_eq!(d.get(&format!("/api/import/{id}/tags"))["write_tag_fixes"], false);
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert_eq!(s["rewritten"], json!([]));
    assert_eq!(hashes(&rip.dir), before, "the files are untouched");
    let rt = record_tags(&d, s["entry"].as_str().unwrap());
    assert!(rt.values().all(|c| c.contains(&"GENRE=Ambient".to_owned())), "{rt:?}");
    d.stop();
}

/// A store download in a ZIP: an edit rewrites the ZIP (setting on) or leaves it as it is (off); either way the
/// record is no longer "as downloaded".
#[test]
fn zip_store_download() {
    for on in [true, false] {
        let d = Daemon::start(&format!("write_tag_fixes = {on}\n"));
        let src = d.dir("src");
        let rip = write_rip(&src.join(ALBUM), &digital()).unwrap();
        let zip = szn_sys::path::canonical(d.dir("store")).unwrap().join(format!("{ALBUM}.zip"));
        zip_dir(&rip.dir, &zip, Some(ALBUM)).unwrap();
        let zip_before = std::fs::read(&zip).unwrap();
        let set = json!({ "kind": "digital", "store": "Bandcamp", "as_downloaded": "true" });
        let id = d.post("/api/import", json!({ "path": zip, "set": set }))["id"].as_u64().unwrap();
        let v = d.wait_import(id);
        assert_eq!(v["state"], "ready", "{v}");
        assert_eq!(v["release"]["digital"]["as_downloaded"], true);
        let pcm = review_pcm(&v);
        let t = d.get(&format!("/api/import/{id}/tags"));
        let one = file_of_track(&t, 2);
        let path = one["path"].as_str().unwrap().to_owned();
        let fix = json!({ "files": [{ "path": path, "tags": with(&one["tags"], "TITLE", "Tone (Single Edit)") }] });
        d.post(&format!("/api/import/{id}/tags"), fix);
        assert_eq!(d.get(&format!("/api/import/{id}"))["release"]["digital"]["as_downloaded"], false);
        let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
        let entry = s["entry"].as_str().unwrap();
        let e = d.get(&format!("/api/entries/{entry}"));
        assert_eq!(e["body"]["digital"], json!({ "store": "Bandcamp", "url": null, "as_downloaded": false }));
        assert!(record_tags(&d, entry)[&path].contains(&"TITLE=Tone (Single Edit)".to_owned()));
        let leftovers: Vec<_> =
            std::fs::read_dir(zip.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(leftovers, [zip.file_name().unwrap()], "no temporary file beside the ZIP");
        if !on {
            assert_eq!(s["rewritten"], json!([]));
            assert!(std::fs::read(&zip).unwrap() == zip_before, "the ZIP is untouched");
            d.stop();
            continue;
        }
        assert_eq!(s["rewritten"], json!([path]));
        // The new ZIP: the edited member carries the fix with the same audio; every other member is as it was.
        let members = |bytes: &[u8]| -> BTreeMap<String, Vec<u8>> {
            let mut a = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
            (0..a.len())
                .map(|i| {
                    let mut f = a.by_index(i).unwrap();
                    let mut b = Vec::new();
                    f.read_to_end(&mut b).unwrap();
                    (f.name().unwrap().into_owned(), b)
                })
                .collect()
        };
        let (old, new) = (members(&zip_before), members(&std::fs::read(&zip).unwrap()));
        assert_eq!(old.keys().collect::<Vec<_>>(), new.keys().collect::<Vec<_>>());
        let edited = old.keys().find(|n| n.ends_with(&format!("/{path}"))).unwrap().clone();
        for (name, b) in &old {
            assert_eq!(b == &new[name], *name != edited, "{name}");
        }
        let member = FileRef::ZipMember { zip: zip.clone(), raw_name: edited.into_bytes() };
        assert!(tags_of(&member).contains(&"TITLE=Tone (Single Edit)".to_owned()));
        assert_eq!(pcm_of(&member), pcm[&path]);
        d.stop();
    }
}

/// A FLAC file with two comment blocks takes no tags: the review says so, the record takes the fix, the file stays
/// as it is while the others are written.
#[test]
fn files_that_take_no_tags_are_fixed_in_the_record() {
    let d = Daemon::start("");
    let rip: Rip = write_rip(&d.dir("rips").join(ALBUM), &cd(Layout::Tracks)).unwrap();
    let odd = rip.audio[1].clone();
    let p = rip.dir.join(&odd);
    let bytes = std::fs::read(&p).unwrap();
    let meta = flacmeta::read_meta(&mut &bytes[..], Keep::All).unwrap();
    let mut blocks = meta.blocks.clone();
    blocks.push(blocks.iter().find(|b| b.kind == flacmeta::VORBIS_COMMENT).unwrap().clone());
    let mut out = flacmeta::write_header(&meta.streaminfo_raw, &blocks).unwrap();
    out.extend_from_slice(&bytes[meta.audio_offset as usize..]);
    std::fs::write(&p, out).unwrap();
    let odd_before = hashes(&rip.dir)[&odd].clone();

    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let t = d.post(&format!("/api/import/{id}/tags"), json!({ "all": { "name": "GENRE", "value": "Ambient" } }));
    for f in t["files"].as_array().unwrap() {
        let is_odd = f["path"] == json!(odd);
        assert_eq!(f["writable"], !is_odd, "{f}");
        let why = if is_odd { json!("This FLAC file has more than one VORBIS_COMMENT block.") } else { Value::Null };
        assert_eq!(f["why"], why);
    }
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    let mut want: Vec<String> = rip.audio.iter().filter(|a| **a != odd).cloned().collect();
    want.sort();
    assert_eq!(strings(&s["rewritten"]), want);
    assert_eq!(hashes(&rip.dir)[&odd], odd_before, "left as it is");
    assert!(record_tags(&d, s["entry"].as_str().unwrap())[&odd].contains(&"GENRE=Ambient".to_owned()));
    d.stop();
}

/// An ID3v2.4 tag with a title and a PRIV frame; with `encrypted`, the PRIV frame is stored encrypted, which lofty
/// does not write back right.
fn id3_tag(title: &str, encrypted: bool) -> Vec<u8> {
    let size = |n: usize| vec![(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
    let frame = |id: &[u8], flags: [u8; 2], body: &[u8]| [id, &size(body.len())[..], &flags[..], body].concat();
    let data = b"example.com/owner\0\x01\x02\xFF";
    let private = if encrypted {
        frame(b"PRIV", [0, 5], &[&[0x81][..], &size(data.len())[..], &data[..]].concat())
    } else {
        frame(b"PRIV", [0, 0], data)
    };
    let body = [frame(b"TIT2", [0, 0], &[&[3][..], title.as_bytes()].concat()), private].concat();
    [&b"ID3\x04\0\0"[..], &size(body.len())[..], &body[..]].concat()
}

/// A WAV file with an `id3 ` chunk added at its end.
fn with_id3(wav: &[u8], tag: &[u8]) -> Vec<u8> {
    let mut b = [wav, &b"id3 "[..], &(tag.len() as u32).to_le_bytes()[..], tag].concat();
    if tag.len() % 2 == 1 {
        b.push(0);
    }
    let riff = (b.len() - 8) as u32;
    b[4..8].copy_from_slice(&riff.to_le_bytes());
    b
}

/// A WAV file whose ID3v2 tag would lose a frame takes no tags: the review says so, the record takes the fix, the
/// file stays as it is. One found only on writing (its tag changed after the review, the tags it shows did not) is
/// left as it is too, and the review then says so; signing goes on.
#[test]
fn id3_tags_that_would_lose_frames_are_fixed_in_the_record() {
    let d = Daemon::start("");
    let rip: Rip = write_rip(&d.dir("rips").join(ALBUM), &RipSpec { codec: Codec::Wav, ..cd(Layout::Tracks) }).unwrap();
    let wavs: Vec<Vec<u8>> = rip.audio.iter().map(|a| std::fs::read(rip.dir.join(a)).unwrap()).collect();
    let put = |i: usize, encrypted: bool| {
        std::fs::write(rip.dir.join(&rip.audio[i]), with_id3(&wavs[i], &id3_tag("A title", encrypted))).unwrap()
    };
    for i in 0..rip.audio.len() {
        put(i, i == 1);
    }
    let (lossy, late) = (rip.audio[1].clone(), rip.audio[2].clone());
    const LOST: &str = "This file's ID3v2 tag has frames that would be lost.";

    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let t = d.post(&format!("/api/import/{id}/tags"), json!({ "all": { "name": "GENRE", "value": "Ambient" } }));
    for f in t["files"].as_array().unwrap() {
        let is_lossy = f["path"] == json!(lossy);
        assert_eq!((&f["format"], &f["writable"]), (&json!("WAV"), &json!(!is_lossy)), "{f}");
        assert_eq!(f["why"], if is_lossy { json!(LOST) } else { Value::Null });
    }
    put(2, true);
    let before = hashes(&rip.dir);
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    let mut want: Vec<String> = rip.audio.iter().filter(|a| ![&lossy, &late].contains(a)).cloned().collect();
    want.sort();
    assert_eq!(strings(&s["rewritten"]), want);
    let after = hashes(&rip.dir);
    assert_eq!(after.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>(), "no temporary file is left");
    for name in [&lossy, &late] {
        assert_eq!(after[name], before[name], "{name} is left as it is");
    }
    for name in &want {
        assert!(tags_of(&FileRef::Path(rip.dir.join(name))).contains(&"GENRE=Ambient".to_owned()), "{name}");
    }
    let rt = record_tags(&d, s["entry"].as_str().unwrap());
    assert!(rt.values().all(|c| c.contains(&"GENRE=Ambient".to_owned())), "{rt:?}");
    let t = d.get(&format!("/api/import/{id}/tags"));
    let late_file = t["files"].as_array().unwrap().iter().find(|f| f["path"] == json!(late)).unwrap().clone();
    assert_eq!((&late_file["writable"], &late_file["why"]), (&json!(false), &json!(LOST)), "{late_file}");
    d.stop();
}

/// An image with a cue: the image is one file holding every track; a fix goes into it, the cue stays as ripped.
#[test]
fn image_and_cue() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join(ALBUM), &cd(Layout::Image)).unwrap();
    let before = hashes(&rip.dir);
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let t = d.get(&format!("/api/import/{id}/tags"));
    let files = t["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let image = &files[0];
    assert_eq!((image["image"].clone(), image["n"].clone()), (json!(true), Value::Null));
    assert_eq!(image["tracks"].as_array().unwrap().len(), rip.tracks.len());
    let path = image["path"].as_str().unwrap().to_owned();
    d.post(&format!("/api/import/{id}/tags"), json!({ "all": { "name": "DATE", "value": "2019-05-01" } }));
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert_eq!(s["rewritten"], json!([path]));
    let after = hashes(&rip.dir);
    for (name, h) in &after {
        assert_eq!(h == &before[name], *name != path, "{name}");
    }
    assert!(tags_of(&FileRef::Path(rip.dir.join(&path))).contains(&"DATE=2019-05-01".to_owned()));
    // Every track cut from the rewritten image has its old PCM hash.
    let slices: Vec<TrackSlice> = v["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| TrackSlice {
            start: t["slice"][0].as_u64().unwrap(),
            end: t["slice"][1].as_u64(),
            cd: false,
            ar_position: None,
        })
        .collect();
    let a = Analyzer::default().analyze(&FileRef::Path(rip.dir.join(&path)), &slices).unwrap();
    let got: Vec<String> = a.tracks.iter().map(|t| t.pcm_id.to_hex()).collect();
    let want: Vec<String> =
        v["tracks"].as_array().unwrap().iter().map(|t| t["pcm_id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(got, want);
    assert_eq!(d.get(&format!("/api/entries/{}", s["entry"].as_str().unwrap()))["body"]["date"], "2019-05-01");
    d.stop();
}

/// Refusals: bad names and values, unknown files, edits of a running or signed import; discarding writes nothing.
#[test]
fn refusals_and_discard() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join(ALBUM), &cd(Layout::Tracks)).unwrap();
    let before = hashes(&rip.dir);
    let (id, _) = d.import(&rip.dir);
    let tags = format!("/api/import/{id}/tags");
    let bad = d.post_refused(&tags, json!({ "files": [{ "path": "nope.flac", "tags": [] }] }), 400);
    assert!(bad.contains("No audio file nope.flac"), "{bad}");
    let bad = d.post_refused(&tags, json!({ "all": { "name": "BAD=NAME", "value": "x" } }), 400);
    assert!(bad.contains("cannot be a tag name"), "{bad}");
    let bad = d.post_refused(&tags, json!({ "all": { "name": "TITLE", "value": "a\u{0}b" } }), 400);
    assert!(bad.contains("NUL"), "{bad}");
    d.post_refused(&tags, json!({ "all": { "name": "TITLE" } }), 400);
    assert!(d.get(&tags)["files"].as_array().unwrap().iter().all(|f| f["edited"] == false), "nothing held");
    d.get_refused("/api/import/999/tags", 400);
    d.post(&tags, json!({ "all": { "name": "GENRE", "value": "Ambient" } }));
    d.post(&format!("/api/import/{id}/discard"), json!({}));
    assert_eq!(hashes(&rip.dir), before, "discarding leaves the files untouched");
    let (id, _) = d.import(&rip.dir);
    d.post(&format!("/api/import/{id}/sign"), json!({}));
    let msg =
        d.post_refused(&format!("/api/import/{id}/tags"), json!({ "all": { "name": "GENRE", "value": "x" } }), 400);
    assert!(msg.contains("already signed"), "{msg}");
    let msg = d.post_refused("/api/import", json!({ "record": "0".repeat(64) }), 400);
    assert!(!msg.is_empty());
    let msg = d.post_refused("/api/import", json!({}), 400);
    assert!(msg.contains("folder or ZIP"), "{msg}");
    d.stop();
}
