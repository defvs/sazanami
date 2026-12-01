//! entries.json, cbor_reject.json, keys.json, version.json, toc.json and normalise.json through szn-model's own code.

mod common;

use common::*;
use szn_model::codec::{self, DecodeError, EntryDecodeError, decode_keep_list, encode_keep_list};
use szn_model::hashes::{audio_range, toc_bytes};
use szn_model::keys::{self, KeyTextError, SecretKey};
use szn_model::*;
use szn_vectors::{array, bytes, hash, load, text, uint};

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
