//! Hand-built typed entries matching entries.json, shared by the tests.
#![allow(dead_code)]

use std::collections::BTreeMap;

use szn_model::codec::{self, encode_keep_list};
use szn_model::keys::SecretKey;
use szn_model::*;
use szn_vectors::{Value as J, array, bytes, hash, lcg_samples, load, text, uint};

pub fn seeds() -> [SecretKey; 3] {
    let v = load("keys.json");
    let k = array(&v["valid"]);
    [0, 1, 2].map(|i| SecretKey::from_seed(&hash(&k[i]["seed"])))
}

pub fn blob(v: &J, name: &str) -> (BlobHash, u64, Vec<u8>) {
    let b = array(&v["blobs"]).iter().find(|b| text(&b["name"]) == name).unwrap_or_else(|| panic!("blob {name}"));
    (BlobHash(hash(&b["blake3"])), uint(&b["size"]), bytes(&b["bytes"]))
}

fn file(path: Option<&str>, role: FileRole, (blob, size, _): (BlobHash, u64, Vec<u8>)) -> ReleaseFile {
    ReleaseFile { path: path.map(str::to_string), role, disc: None, blob, size }
}

pub fn s(x: &str) -> Option<String> {
    Some(x.to_string())
}

const TITLES: [&str; 3] = ["一曲目", "二曲目", "三曲目"];
const FOLDER: &str = "[2026.08.29] [テストサークル] [TEST-0001] テストアルバム";

fn track_path(i: usize) -> String {
    format!("{:02}. {}.flac", i + 1, TITLES[i])
}

pub fn tags_snapshot(cover: BlobHash) -> TagsSnapshot {
    let comment: Vec<u8> = [b"COMMENT=".as_slice(), &[0x83, 0x56, 0x83, 0x74, 0x83, 0x67, b'J', b'I', b'S']].concat();
    TagsSnapshot {
        v: 1,
        files: (0..3)
            .map(|i| TagsFile {
                path: Some(track_path(i)),
                disc: None,
                n: None,
                vendor: b"reference libFLAC 1.3.3 20190804".to_vec(),
                comments: vec![
                    format!("TITLE={}", TITLES[i]).into_bytes(),
                    "ARTIST=テストサークル".as_bytes().to_vec(),
                    "ALBUM=テストアルバム".as_bytes().to_vec(),
                    format!("TRACKNUMBER={}", i + 1).into_bytes(),
                    comment.clone(),
                    b"NO EQUALS SIGN".to_vec(),
                ],
                pictures: vec![Picture {
                    picture_type: 3,
                    mime: "image/jpeg".into(),
                    desc: vec![],
                    width: 0,
                    height: 0,
                    depth: 0,
                    colors: 0,
                    blob: cover,
                }],
                cuesheet: None,
            })
            .collect(),
    }
}

pub fn cd_release(v: &J) -> Release {
    let cd = load("cd.json");
    let tocs = load("toc.json");
    let toc = &array(&tocs["cases"])[0];
    let disc = &array(&cd["discs"])[0];
    let tracks = array(&disc["tracks"])
        .iter()
        .enumerate()
        .map(|(i, t)| Track {
            n: uint(&t["n"]) as u32,
            pcm_id: PcmId(hash(&t["pcm_id"])),
            rate: 44100,
            bits: 16,
            channels: 2,
            frames: uint(&t["frames"]),
            title: s(TITLES[i]),
            artist: s("テストサークル"),
            path: Some(track_path(i)),
            orig: Some(OrigFile {
                size: 1_000_000 + i as u64,
                blake3: *blake3::hash(format!("original file {}", i + 1).as_bytes()).as_bytes(),
            }),
            crc32: Some(uint(&t["crc32"]) as u32),
            crc32_skip_zero: Some(uint(&t["crc32_skip_zero"]) as u32),
            ar1: Some(uint(&t["ar1"]) as u32),
            ar2: Some(uint(&t["ar2"]) as u32),
        })
        .collect();
    let toc_entries = array(&toc["toc"])
        .iter()
        .map(|t| TocEntry { n: uint(&t["n"]) as u8, lba: uint(&t["lba"]) as u32, audio: t["audio"].as_bool().unwrap() })
        .collect();
    Release {
        kind: ReleaseKind::Cd,
        folder: FOLDER.into(),
        container: Some(Container { zip: format!("{FOLDER}.zip"), root: s(FOLDER) }),
        title: "テストアルバム".into(),
        artist: "テストサークル".into(),
        title_latin: s("Test Album"),
        artist_latin: s("Test Circle"),
        catalog: s("TEST-0001"),
        event: s("C108"),
        label: None,
        date: s("2026-08-29"),
        ids: Some(ReleaseIds { vgmdb: s("123456"), ..Default::default() }),
        claimed_ripper: s("ripper"),
        comment: None,
        digital: None,
        discs: vec![Disc {
            n: 1,
            cd: Some(CdDisc {
                toc: toc_entries,
                leadout: uint(&toc["leadout"]) as u32,
                layout: DiscLayout::Tracks,
                software: s("Exact Audio Copy V1.6"),
                drive: s("TEST DRIVE"),
                read_offset: Some(-472),
                gap_mode: s("Appended to previous track"),
            }),
            tracks,
        }],
        files: vec![
            file(Some("TEST-0001.log"), FileRole::Log, blob(v, "log")),
            file(Some("TEST-0001.cue"), FileRole::Cue, blob(v, "cue")),
            file(Some("TEST-0001.m3u"), FileRole::Playlist, blob(v, "playlist")),
            file(Some("Cover.jpg"), FileRole::Cover, blob(v, "cover")),
            file(Some("Scans/Back.jpg"), FileRole::Scan, blob(v, "scan")),
            file(None, FileRole::Tags, blob(v, "tags snapshot (CBOR)")),
            file(None, FileRole::Thumb, blob(v, "thumb")),
        ],
        supersedes: None,
    }
}

/// `pcm_id` of the synthetic 24-bit tracks: BLAKE3 of the S header and the samples (SPEC §2).
pub fn digital_pcm_id(i: usize) -> PcmId {
    let frames = 480 + i;
    let mut s = b"SZP1".to_vec();
    s.extend_from_slice(&48000u32.to_le_bytes());
    s.extend_from_slice(&24u16.to_le_bytes());
    s.extend_from_slice(&2u16.to_le_bytes());
    s.extend_from_slice(&0u32.to_le_bytes());
    for x in lcg_samples(100 + i as u32, frames * 2, 24) {
        s.extend_from_slice(&x.to_le_bytes()[..3]);
    }
    PcmId(*blake3::hash(&s).as_bytes())
}

pub fn digital_release(v: &J) -> Release {
    let tracks = (0..2)
        .map(|i| Track {
            n: i as u32 + 1,
            pcm_id: digital_pcm_id(i),
            rate: 48000,
            bits: 24,
            channels: 2,
            frames: 480 + i as u64,
            title: Some(format!("Track {}", i + 1)),
            artist: None,
            path: Some(format!("Test Artist - Digital Album - 0{} Track {}.flac", i + 1, i + 1)),
            orig: Some(OrigFile {
                size: 2_000_000 + i as u64,
                blake3: *blake3::hash(format!("store file {}", i + 1).as_bytes()).as_bytes(),
            }),
            crc32: None,
            crc32_skip_zero: None,
            ar1: None,
            ar2: None,
        })
        .collect();
    Release {
        kind: ReleaseKind::Digital,
        folder: "Test Artist - Digital Album".into(),
        container: Some(Container { zip: "Test Artist - Digital Album.zip".into(), root: None }),
        title: "Digital Album".into(),
        artist: "Test Artist".into(),
        title_latin: None,
        artist_latin: None,
        catalog: None,
        event: None,
        label: None,
        date: s("2026-10"),
        ids: None,
        claimed_ripper: None,
        comment: None,
        digital: Some(Digital {
            store: "Bandcamp".into(),
            url: s("https://example.bandcamp.com/album/digital-album"),
            as_downloaded: true,
        }),
        discs: vec![Disc { n: 1, cd: None, tracks }],
        files: vec![file(Some("cover.png"), FileRole::Cover, blob(v, "digital cover"))],
        supersedes: None,
    }
}

pub const T0: u64 = 1_796_126_400_000;

/// The typed entries of entries.json in order, built by hand, with the signer's index (0 root, 1 device).
pub fn typed_entries(v: &J) -> Vec<(Entry, usize)> {
    let [root, device, other] = seeds().map(|k| k.public());
    let entry = |ts: u64, signer: usize, body: EntryBody| {
        (Entry { v: 1, author: root, signer: if signer == 0 { root } else { device }, ts: T0 + ts, body }, signer)
    };
    let id_of = |e: &Entry| entry_id(&e.encode().unwrap());
    let cd = cd_release(v);
    let dig = digital_release(v);
    let cd_version = version_id(&cd);
    let dig_version = version_id(&dig);
    let mut out = vec![
        entry(0, 0, EntryBody::Device(Device { key: device, label: None })),
        entry(1, 0, EntryBody::Device(Device { key: device, label: s("desktop") })),
        entry(
            2,
            1,
            EntryBody::Profile(Profile { name: "テスト".into(), about: s("Synthetic test identity"), avatar: None }),
        ),
        entry(3, 1, EntryBody::Release(Box::new(cd))),
        entry(4, 1, EntryBody::Release(Box::new(dig))),
        entry(5, 1, EntryBody::Trust(Trust { key: other, note: s("Good rips") })),
        entry(6, 1, EntryBody::Untrust(KeyTarget { key: other })),
        entry(7, 1, EntryBody::Block(Block { key: other, reason: s("spam") })),
        entry(8, 1, EntryBody::Unblock(KeyTarget { key: other })),
    ];
    let cd_id = id_of(&out[3].0);
    let dig_id = id_of(&out[4].0);
    let trust_id = id_of(&out[5].0);
    out.push(entry(
        9,
        1,
        EntryBody::Note(Note {
            target: NoteTarget::Entry(cd_id),
            kind: NoteKind::Metadata,
            text: s("Catalog number was a typo"),
            fields: Some(BTreeMap::from([
                ("ALBUM".to_string(), "テストアルバム (改訂)".to_string()),
                ("CATALOGNUMBER".to_string(), String::new()),
            ])),
            other: None,
        }),
    ));
    let note_id = id_of(&out[9].0);
    out.push(entry(
        10,
        1,
        EntryBody::Note(Note {
            target: NoteTarget::Version(cd_version),
            kind: NoteKind::SameRelease,
            text: None,
            fields: None,
            other: Some(NoteTarget::Version(dig_version)),
        }),
    ));
    out.push(entry(11, 1, EntryBody::Retract(Retract { entry: trust_id })));
    out.push(entry(
        12,
        0,
        EntryBody::Revoke(Revoke { key: device, keep: Some(vec![cd_id, note_id]), keep_blob: None }),
    ));
    let keep_blob = codec::blob_hash(&encode_keep_list(&[dig_id]));
    out.push(entry(13, 0, EntryBody::Revoke(Revoke { key: device, keep: None, keep_blob: Some(keep_blob) })));
    out
}
