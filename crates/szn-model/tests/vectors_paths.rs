//! `paths.json` (SPEC §10, and the record rule of §5) through szn-model's path check, name mapping and collision
//! check.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use szn_model::paths::{check_collisions, check_component, check_path, map_name};
use szn_vectors::{array, load, text};

#[test]
fn map() {
    let v = load("paths.json");
    for m in array(&v["map"]) {
        let mapped = map_name(text(&m["name"]));
        assert_eq!(mapped, text(&m["mapped"]), "{:?}", m["name"]);
        assert_eq!(check_component(&mapped), Ok(()), "{mapped:?}");
    }
}

#[test]
fn single_paths() {
    let v = load("paths.json");
    for p in array(&v["valid"]) {
        assert_eq!(check_path(text(p)), Ok(()), "{p}");
    }
    for p in array(&v["invalid"]) {
        let err = check_path(text(&p["path"])).expect_err(text(&p["path"]));
        assert_eq!(err.reason(), text(&p["reason"]), "{:?}", p["path"]);
    }
}

#[test]
fn collisions() {
    let v = load("paths.json");
    for set in array(&v["colliding"]) {
        let paths: Vec<&str> = array(&set["paths"]).iter().map(text).collect();
        let err = check_collisions(paths.iter().copied()).expect_err("colliding");
        assert_eq!(err.reason(), text(&set["reason"]), "{set}");
    }
    for set in array(&v["not_colliding"]) {
        assert_eq!(check_collisions(array(set).iter().map(text)), Ok(()), "{set}");
    }
}

#[test]
fn records() {
    use szn_model::paths::release_paths;
    use szn_model::{
        BlobHash, CdDisc, Disc, DiscLayout, FileRole, PcmId, Release, ReleaseFile, ReleaseKind, TocEntry, Track,
    };
    let v = load("paths.json");
    for r in array(&v["records"]) {
        let discs = array(&r["discs"])
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let layout = if d["layout"] == "image" { DiscLayout::Image } else { DiscLayout::Tracks };
                let tracks: Vec<Track> = array(&d["tracks"])
                    .iter()
                    .enumerate()
                    .map(|(k, p)| Track {
                        n: k as u32 + 1,
                        pcm_id: PcmId([k as u8; 32]),
                        rate: 44100,
                        bits: 16,
                        channels: 2,
                        frames: 588,
                        title: None,
                        artist: None,
                        path: Some(text(p).to_string()),
                        orig: None,
                        crc32: None,
                        crc32_skip_zero: None,
                        ar1: None,
                        ar2: None,
                    })
                    .collect();
                let toc = (1..=tracks.len() as u8).map(|n| TocEntry { n, lba: n as u32 * 10, audio: true }).collect();
                Disc {
                    n: i as u32 + 1,
                    cd: Some(CdDisc {
                        toc,
                        leadout: 2000,
                        layout,
                        software: None,
                        drive: None,
                        read_offset: None,
                        gap_mode: None,
                    }),
                    tracks,
                }
            })
            .collect();
        let files = array(&r["files"])
            .iter()
            .map(|p| ReleaseFile {
                path: Some(text(p).to_string()),
                role: FileRole::Other,
                disc: None,
                blob: BlobHash([0; 32]),
                size: 0,
            })
            .collect();
        let release = Release {
            kind: ReleaseKind::Cd,
            folder: "f".into(),
            container: None,
            title: "t".into(),
            artist: "a".into(),
            title_latin: None,
            artist_latin: None,
            catalog: None,
            event: None,
            label: None,
            date: None,
            ids: None,
            claimed_ripper: None,
            comment: None,
            digital: None,
            discs,
            files,
            supersedes: None,
        };
        let got = check_collisions(release_paths(&release)).err().map(|e| e.reason());
        assert_eq!(got, r["reason"].as_str(), "{}", r["name"]);
    }
}
