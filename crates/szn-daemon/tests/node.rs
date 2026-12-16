//! The node routes of the desktop app that work without a network (SPEC §10): settings, the name template's example,
//! playing library tracks as WAV byte ranges, and the transfer fields of `/api/status`. A daemon run in this process
//! on a new node in a temp dir, on synthetic rips written by this workspace's FLAC encoder or as WAV (no tool needed).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;

use common::daemon::{Daemon, SLOW};
use common::*;
use serde_json::{Value, json};
use szn_fixtures::{Codec, Layout, Rip, RipSpec, Signal, TrackSpec, sample_disc, write_rip};
use szn_model::{PcmFormat, PcmId};

/// Adds `dir` as a shared library folder and waits for its scan to index `tracks` tracks.
fn add_scanned(d: &Daemon, dir: &Path, tracks: u64) {
    let dir = szn_sys::path::canonical(dir).unwrap();
    d.post("/api/library/add", json!({ "path": dir, "shared": true }));
    let done = || {
        let all = d.get("/api/library");
        let f = all["folders"].as_array().unwrap().iter().find(|f| f["path"] == json!(dir)).cloned();
        f.is_some_and(|f| !f["last_report"].is_null() && f["scanning"].is_null() && f["tracks"] == json!(tracks))
    };
    assert!(wait_for(SLOW, done).is_some(), "{}", d.get("/api/library"));
}

/// A rip of digital audio (no log or cue) in `format`.
fn digital(album: &str, format: PcmFormat, seconds: &[u64]) -> RipSpec {
    let tracks = seconds
        .iter()
        .enumerate()
        .map(|(i, s)| {
            TrackSpec::new(&format!("Part {}", i + 1), s * u64::from(format.rate), Signal::Noise { seed: i as u32 })
        })
        .collect();
    RipSpec {
        format,
        codec: Codec::FlacInternal,
        log: None,
        cue: false,
        ..RipSpec::cd("Synthetic Artist", album, tracks)
    }
}

fn play(d: &Daemon, pcm: &str, offset: u64, len: u64) -> common::daemon::Raw {
    d.raw("GET", &format!("/api/play/{pcm}?offset={offset}&len={len}"), &[("Authorization", &d.bearer())], None)
}

/// Reads a track's whole WAV file in ranges of `step` bytes, checks it, and gives the `S` it holds.
fn read_wav(d: &Daemon, pcm: &PcmId, step: u64) -> Vec<u8> {
    let hex = pcm.to_hex();
    let st = d.get(&format!("/api/play/{hex}/state"));
    assert_eq!(
        (st["held"].clone(), st["state"].clone(), st["error"].clone()),
        (json!(true), json!("held"), json!(null))
    );
    let size = st["size"].as_u64().unwrap();
    assert_eq!(st["ready"], json!(size), "{st}");
    let mut wav = Vec::new();
    while (wav.len() as u64) < size {
        let r = play(d, &hex, wav.len() as u64, step);
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("content-type"), Some("audio/wav"));
        let want = step.min(size - wav.len() as u64);
        assert_eq!(r.bytes.len() as u64, want, "a held track gives the whole range");
        let range = format!("bytes {}-{}/{size}", wav.len(), wav.len() as u64 + want - 1);
        assert_eq!(r.header("content-range"), Some(range.as_str()));
        wav.extend_from_slice(&r.bytes);
    }
    assert_eq!(play(d, &hex, size, 10).status, 416);
    // Any range is the same bytes.
    for (o, l) in [(0, 1), (10, 50), (40, 40), (size - 3, 100)] {
        let r = play(d, &hex, o, l);
        assert_eq!(r.bytes, wav[o as usize..(o + l).min(size) as usize], "{o} {l}");
    }
    // The RIFF header, then S without its own header.
    assert_eq!((&wav[..4], &wav[8..16]), (&b"RIFF"[..], &b"WAVEfmt "[..]));
    assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()) as u64, size - 8);
    let extensible = u16::from_le_bytes(wav[20..22].try_into().unwrap()) == 0xFFFE;
    let hl = if extensible { 68 } else { 44 };
    assert_eq!(&wav[hl - 8..hl - 4], b"data");
    assert_eq!(u32::from_le_bytes(wav[hl - 4..hl].try_into().unwrap()) as usize, wav.len() - hl);
    let format = PcmFormat {
        channels: u16::from_le_bytes(wav[22..24].try_into().unwrap()),
        rate: u32::from_le_bytes(wav[24..28].try_into().unwrap()),
        bits: u16::from_le_bytes(wav[34..36].try_into().unwrap()),
    };
    assert_eq!(extensible, format.bits > 16, "{format:?}");
    if extensible {
        assert_eq!(u16::from_le_bytes(wav[38..40].try_into().unwrap()), format.bits, "valid bits");
        let mask = u32::from_le_bytes(wav[40..44].try_into().unwrap());
        assert_eq!(mask, if format.channels == 1 { 4 } else { 3 });
    }
    let frames = (wav.len() - hl) as u64 / format.frame_size();
    let seconds = st["seconds"].as_f64().unwrap();
    assert!((seconds - frames as f64 / f64::from(format.rate)).abs() < 1e-9, "{st}");
    let mut s = szn_audio::pcm::header(&format).to_vec();
    s.extend_from_slice(&wav[hl..]);
    s
}

fn check_rip(d: &Daemon, rip: &Rip, step: u64) {
    for t in &rip.tracks {
        let pcm = t.pcm_id.unwrap();
        let s = read_wav(d, &pcm, step);
        assert_eq!(szn_audio::pcm::pcm_id(&s), pcm, "the audio of {} hashes to its ID", t.title);
    }
}

/// `/api/play` on library tracks: CD tracks in an image (WAV), 24-bit stereo and mono tracks (FLAC) over several
/// pieces of `S`; ranges, sizes, the state, and the refusals.
#[test]
fn play_library_tracks() {
    let d = Daemon::start("");
    let lib = d.dir("lib");
    let image = RipSpec { layout: Layout::Image, codec: Codec::Wav, ..sample_disc() };
    let image = write_rip(&lib.join("Image"), &image).unwrap();
    let hires =
        write_rip(&lib.join("Hires"), &digital("Hires", PcmFormat { rate: 96000, bits: 24, channels: 2 }, &[12, 1]))
            .unwrap();
    let mono =
        write_rip(&lib.join("Mono"), &digital("Mono", PcmFormat { rate: 48000, bits: 24, channels: 1 }, &[3])).unwrap();
    add_scanned(&d, &lib, (image.tracks.len() + hires.tracks.len() + mono.tracks.len()) as u64);

    check_rip(&d, &image, 1 << 20);
    check_rip(&d, &hires, 4 << 20);
    check_rip(&d, &hires, 777_777);
    check_rip(&d, &mono, 3 << 20);
    // At most 4 MiB a read.
    let big = hires.tracks[0].pcm_id.unwrap().to_hex();
    assert_eq!(play(&d, &big, 0, 64 << 20).bytes.len(), 4 << 20);

    let unknown = PcmId([7; 32]).to_hex();
    let st = d.get(&format!("/api/play/{unknown}/state"));
    assert_eq!(st, json!({ "held": false, "size": null, "ready": 0, "seconds": null, "state": "none", "error": null }));
    assert!(d.get_refused(&format!("/api/play/{unknown}?offset=0&len=10"), 404).contains("neither held"));
    assert!(d.get_refused("/api/play/abc?offset=0&len=10", 400).contains("not a track ID"));
    assert!(d.get_refused("/api/play/abc/state", 400).contains("not a track ID"));
    d.stop();
}

/// `GET/POST /api/settings`: every setting with its default, several at once, applied or waiting for a restart, and
/// a refused change writes nothing.
#[test]
fn settings() {
    let d = Daemon::start("upload_slots = 4\n");
    let v = d.get("/api/settings");
    let s = &v["settings"];
    assert_eq!((s["upload_slots"].clone(), v["defaults"]["upload_slots"].clone()), (json!(4), json!(8)));
    assert_eq!((s["write_tag_fixes"].clone(), s["download_apply_corrections"].clone()), (json!(true), json!(false)));
    assert_eq!((s["p2p_port"].clone(), v["defaults"]["p2p_port"].clone()), (json!(0), json!(0)));
    assert_eq!(s["mdns"], false);
    assert_eq!(v["defaults"]["mdns"], true);
    assert_eq!(v["pending"], json!([]));
    let restart: Vec<&str> = v["restart"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(restart.contains(&"p2p_port") && restart.contains(&"api_listen") && !restart.contains(&"upload_slots"));
    assert_eq!(v["download_dir"], s["download_dir"]);

    let v = d.post("/api/settings", json!({ "upload_slots": 2, "write_tag_fixes": false, "sync_interval_secs": 90 }));
    let s = &v["settings"];
    assert_eq!(
        [&s["upload_slots"], &s["write_tag_fixes"], &s["sync_interval_secs"]],
        [&json!(2), &json!(false), &json!(90)]
    );
    assert_eq!(v["pending"], json!([]), "applied at once");
    let file = d.data.join("config.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    for line in ["upload_slots = 2\n", "write_tag_fixes = false\n", "sync_interval_secs = 90\n", "mdns = false\n"] {
        assert_eq!(text.matches(line).count(), 1, "{line}: {text}");
    }
    assert_eq!(text.matches("upload_slots").count(), 1, "{text}");

    let v = d.post("/api/settings", json!({ "p2p_port": 4100 }));
    assert_eq!(v["settings"]["p2p_port"], 4100);
    assert_eq!(v["settings"]["p2p_listen"].as_array().unwrap().len(), 4, "{v}");
    assert!(v["pending"].as_array().unwrap().contains(&json!("p2p_port")), "{v}");
    let v = d.post("/api/settings", json!({ "p2p_listen": ["/ip4/127.0.0.1/tcp/4200"] }));
    assert_eq!(v["settings"]["p2p_port"], Value::Null, "a custom listen list has no one port");
    let v = d.post("/api/settings", json!({ "p2p_port": 0 }));
    assert_eq!((v["settings"]["p2p_port"].clone(), v["settings"]["p2p_listen"].clone()), (json!(0), json!([])));
    assert_eq!(v["pending"], json!([]), "back to what the node started with");

    let before = std::fs::read(&file).unwrap();
    for (bad, msg) in [
        (json!({ "upload_slots": 3, "nope": 1 }), "nope: no such setting"),
        (json!({ "upload_slots": 0 }), "upload_slots: at least 1"),
        (json!({ "upload_slots": "three" }), "upload_slots: "),
        (json!({ "p2p_port": 70000 }), "p2p_port: "),
        (json!({ "bootstrap": ["not an address"] }), "bootstrap: "),
        (json!({}), "no setting given"),
    ] {
        let m = d.post_refused("/api/settings", bad.clone(), 400);
        assert!(m.starts_with(msg), "{bad}: {m}");
    }
    assert_eq!(std::fs::read(&file).unwrap(), before, "nothing written");
    assert_eq!(d.get("/api/settings")["settings"]["upload_slots"], 2);
    d.stop();
}

/// `POST /api/name`: the example path and folder of a name template on a record, and a bad template's error; the
/// transfer fields of `/api/status` without a network.
#[test]
fn name_example_and_status() {
    let d = Daemon::start("");
    let lib = d.dir("lib");
    let spec = RipSpec { codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&lib.join("Synthetic Album"), &spec).unwrap();
    add_scanned(&d, &lib, rip.tracks.len() as u64);
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let entry = d.post(&format!("/api/import/{id}/sign"), json!({}))["entry"].as_str().unwrap().to_owned();

    let n = d.post("/api/name", json!({ "template": "%artist%/%album%/%tracknum%. %track%", "target": entry }));
    assert_eq!(n["error"], Value::Null, "{n}");
    assert_eq!(n["folder"], "Synthetic Artist/Synthetic Album", "{n}");
    let example = n["example"].as_str().unwrap();
    assert_eq!(example, "Synthetic Artist/Synthetic Album/00. Hidden.flac", "the first track is the hidden one");
    let one = d.post("/api/name", json!({ "template": "%tracknum% %track%", "target": entry, "tracks": ["2"] }));
    assert!(one["example"].as_str().unwrap().starts_with("02 Tone"), "{one}");
    let zip = d.post("/api/name", json!({ "template": "", "target": entry, "zip": true }));
    assert_eq!(zip["example"], zip["folder"], "{zip}");
    let bad = d.post("/api/name", json!({ "template": "'%artist%", "target": entry }));
    assert!(bad["error"].as_str().is_some_and(|e| !e.is_empty()) && bad["example"].is_null(), "{bad}");
    d.post_refused("/api/name", json!({ "template": "", "target": "nothing" }), 400);

    let s = d.get("/api/status");
    assert_eq!((s["down_rate"].clone(), s["up_rate"].clone()), (json!(0), json!(0)));
    assert_eq!(s["jobs"], json!({ "running": 0, "paused": 0, "done": 0, "failed": 0, "cancelled": 0, "uploading": 0 }));
    for path in ["/api/uploads", "/api/downloads/1"] {
        d.get_refused(path, 503);
    }
    for path in ["/api/downloads/clear", "/api/downloads/1/pause", "/api/preview/stop"] {
        d.post_refused(path, json!({}), 503);
    }
    d.stop();
}
