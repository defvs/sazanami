//! entries.json, cbor_reject.json, keys.json, version.json, toc.json and normalise.json through szn-model's own code.

use std::collections::BTreeMap;

use szn_model::codec::{self, DecodeError, EntryDecodeError, decode_keep_list, encode_keep_list};
use szn_model::hashes::{audio_range, toc_bytes};
use szn_model::keys::{self, KeyTextError, SecretKey};
use szn_model::*;
use szn_vectors::{Value as J, array, bytes, hash, lcg_samples, load, text, uint};

fn seeds() -> [SecretKey; 3] {
    let v = load("keys.json");
    let k = array(&v["valid"]);
    [0, 1, 2].map(|i| SecretKey::from_seed(&hash(&k[i]["seed"])))
}

fn blob(v: &J, name: &str) -> (BlobHash, u64, Vec<u8>) {
    let b = array(&v["blobs"]).iter().find(|b| text(&b["name"]) == name).unwrap_or_else(|| panic!("blob {name}"));
    (BlobHash(hash(&b["blake3"])), uint(&b["size"]), bytes(&b["bytes"]))
}

fn file(path: Option<&str>, role: FileRole, (blob, size, _): (BlobHash, u64, Vec<u8>)) -> ReleaseFile {
    ReleaseFile { path: path.map(str::to_string), role, disc: None, blob, size }
}

fn s(x: &str) -> Option<String> {
    Some(x.to_string())
}

const TITLES: [&str; 3] = ["一曲目", "二曲目", "三曲目"];
const FOLDER: &str = "[2026.08.29] [テストサークル] [TEST-0001] テストアルバム";

fn track_path(i: usize) -> String {
    format!("{:02}. {}.flac", i + 1, TITLES[i])
}

fn tags_snapshot(cover: BlobHash) -> TagsSnapshot {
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

fn cd_release(v: &J) -> Release {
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
fn digital_pcm_id(i: usize) -> PcmId {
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

fn digital_release(v: &J) -> Release {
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

const T0: u64 = 1_796_126_400_000;

/// The typed entries of entries.json in order, built by hand, with the signer's index (0 root, 1 device).
fn typed_entries(v: &J) -> Vec<(Entry, usize)> {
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

#[test]
fn entries() {
    let v = load("entries.json");
    let keys = seeds();
    assert_eq!(keys.each_ref().map(|k| k.public().0), ["root", "device", "other"].map(|n| hash(&v["keys"][n])));
    let cases = array(&v["entries"]);
    let typed = typed_entries(&v);
    assert_eq!(cases.len(), typed.len());
    for (case, (entry, signer)) in cases.iter().zip(&typed) {
        let name = text(&case["name"]);
        let eb = entry.encode().unwrap();
        assert_eq!(hex::encode(&eb), text(&case["entry_bytes"]), "{name}");
        assert_eq!(entry_id(&eb), EntryId(hash(&case["entry_id"])), "{name}");
        assert_eq!(entry.body.entry_type().unwrap().name(), text(&case["type"]), "{name}");
        let signed = keys[*signer].sign_entry_bytes(eb.clone());
        assert_eq!(hex::encode(signed.sig.0), text(&case["sig"]), "{name}");
        assert_eq!(hex::encode(signed.to_wire()), text(&case["wire"]), "{name}");
        assert!(verify(&entry.signer, &keys::signing_input(&eb), &signed.sig), "{name}");
        let from_wire = SignedEntry::from_wire(&bytes(&case["wire"])).unwrap();
        assert_eq!(from_wire, signed, "{name}");
        assert_eq!(&decode_entry(&eb).unwrap(), entry, "{name}");
        let env = decode_envelope(&eb).unwrap();
        assert_eq!(env.entry_type(), entry.body.entry_type(), "{name}");
    }
    // Hashes in the bodies agree with the blobs.
    let (tags_hash, _, tags_bytes) = blob(&v, "tags snapshot (CBOR)");
    let tags = tags_snapshot(blob(&v, "cover").0);
    assert_eq!(tags.to_cbor(), tags_bytes);
    assert_eq!(codec::blob_hash(&tags_bytes), tags_hash);
    assert_eq!(TagsSnapshot::from_cbor(&tags_bytes).unwrap(), tags);
    let (keep_hash, _, keep_bytes) = blob(&v, "keep list (CBOR)");
    let dig_id = entry_id(&typed[4].0.encode().unwrap());
    assert_eq!(encode_keep_list(&[dig_id]), keep_bytes);
    assert_eq!(codec::blob_hash(&keep_bytes), keep_hash);
    assert_eq!(decode_keep_list(&keep_bytes).unwrap(), vec![dig_id]);
    for b in array(&v["blobs"]) {
        assert_eq!(codec::blob_hash(&bytes(&b["bytes"])).0, hash(&b["blake3"]));
    }
}

#[test]
fn cbor_reject() {
    let v = load("cbor_reject.json");
    let device = seeds()[1].public();
    let rejects = array(&v["reject"]);
    assert_eq!(rejects.len(), 21);
    for case in rejects {
        let name = text(&case["name"]);
        let eb = bytes(&case["entry_bytes"]);
        assert!(matches!(decode_envelope(&eb), Err(DecodeError::Cbor(_))), "{name}: {:?}", decode_envelope(&eb));
        assert!(matches!(decode_entry(&eb), Err(EntryDecodeError::Encoding(_))), "{name}");
        // The signature is good: only the encoding check refuses it.
        let sig = Signature(bytes(&case["sig"]).try_into().unwrap());
        assert!(verify(&device, &keys::signing_input(&eb), &sig), "{name}");
        // The wire pair itself is well formed.
        assert_eq!(SignedEntry::from_wire(&bytes(&case["wire"])).unwrap().entry_bytes, eb, "{name}");
    }
    let accepts = array(&v["accept"]);
    assert_eq!(accepts.len(), 3);
    for case in accepts {
        let name = text(&case["name"]);
        let eb = bytes(&case["entry_bytes"]);
        let entry = decode_entry(&eb).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(entry.body, EntryBody::Trust(Trust { key: seeds()[2].public(), note: s("x") }), "{name}");
        assert_eq!(entry_id(&eb), EntryId(hash(&case["entry_id"])), "{name}");
        assert_eq!(cbor::encode(&cbor::decode_strict(&eb).unwrap()), eb, "{name}");
    }
}

#[test]
fn key_text() {
    let v = load("keys.json");
    for k in array(&v["valid"]) {
        let sk = SecretKey::from_seed(&hash(&k["seed"]));
        let pk = sk.public();
        assert_eq!(pk.0, hash(&k["public"]));
        assert_eq!(key_to_text(&pk, KeyRole::Identity), text(&k["szn"]));
        assert_eq!(key_to_text(&pk, KeyRole::Device), text(&k["szd"]));
        assert_eq!(fingerprint(&pk, KeyRole::Identity), text(&k["fingerprint"]));
        assert_eq!(fingerprint(&pk, KeyRole::Device), text(&k["device_fingerprint"]));
        assert_eq!(key_from_text(text(&k["szn"]), KeyRole::Identity), Ok(pk));
        assert_eq!(key_from_text(text(&k["szd"]), KeyRole::Device), Ok(pk));
        assert_eq!(parse_follow(&follow_link(&pk)), Ok(pk));
    }
    let role = |hrp: &str| if hrp == "szn" { KeyRole::Identity } else { KeyRole::Device };
    for k in array(&v["accepted"]) {
        let pk = key_from_text(text(&k["text"]), role(text(&k["expected_hrp"])));
        assert_eq!(pk, Ok(PublicKey(hash(&k["public"]))), "{}", k["name"]);
    }
    let invalid = array(&v["invalid"]);
    assert_eq!(invalid.len(), 12);
    for k in invalid {
        let e: KeyTextError =
            key_from_text(text(&k["text"]), role(text(&k["expected_hrp"]))).expect_err(text(&k["name"]));
        assert_eq!(e.reason(), text(&k["reason"]), "{}", k["name"]);
    }
}

#[test]
fn version_and_toc() {
    for case in array(&load("version.json")["cases"]) {
        let tracks = array(&case["tracks"]);
        let mut discs: Vec<Disc> = Vec::new();
        for t in tracks {
            let d = uint(&t["disc"]) as u32;
            if discs.last().map(|x| x.n) != Some(d) {
                discs.push(Disc { n: d, cd: None, tracks: vec![] });
            }
            discs.last_mut().unwrap().tracks.push(Track {
                n: uint(&t["n"]) as u32,
                pcm_id: PcmId(hash(&t["pcm_id"])),
                rate: 44100,
                bits: 16,
                channels: 2,
                frames: 1,
                title: None,
                artist: None,
                path: None,
                orig: None,
                crc32: None,
                crc32_skip_zero: None,
                ar1: None,
                ar2: None,
            });
        }
        let ids = hashes::version_tracks(&Release { discs, ..digital_release(&load("entries.json")) });
        let hashed = bytes(&case["hashed"]);
        assert_eq!(hashed[4..8], (ids.len() as u32).to_le_bytes());
        assert_eq!(version_id_of(&ids), VersionId(hash(&case["version_id"])), "{}", case["name"]);
    }
    for case in array(&load("toc.json")["cases"]) {
        let toc: Vec<TocEntry> = array(&case["toc"])
            .iter()
            .map(|t| TocEntry {
                n: uint(&t["n"]) as u8,
                lba: uint(&t["lba"]) as u32,
                audio: t["audio"].as_bool().unwrap(),
            })
            .collect();
        let leadout = uint(&case["leadout"]) as u32;
        assert_eq!(toc_bytes(&toc, leadout).unwrap(), bytes(&case["hashed"]), "{}", case["name"]);
        assert_eq!(toc_id(&toc, leadout), Some(TocId(hash(&case["toc_id"]))), "{}", case["name"]);
        let range = (uint(&case["first_audio"]) as u8, uint(&case["last_audio"]) as u8);
        assert_eq!(audio_range(&toc), Some(range), "{}", case["name"]);
    }
}

#[test]
fn normalisation() {
    let v = load("normalise.json");
    let cases = array(&v["cases"]);
    for case in cases {
        assert_eq!(search::normalise(text(&case["input"])), text(&case["output"]), "{:?}", case["input"]);
    }
    for (input, output) in [("ゲ\u{2014}ム", "ゲーム"), ("TEST\u{2212}0001", "test-0001"), ("a-b", "a-b")] {
        assert!(cases.iter().any(|c| text(&c["input"]) == input && text(&c["output"]) == output), "{input}");
    }
}
