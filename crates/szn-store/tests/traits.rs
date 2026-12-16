//! The SQLite store against the shared trait tests of `szn_model::conformance`, the same ones the in-memory doubles
//! pass, and the vectors through `EntryStore::insert`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::*;
use szn_model::codec::{MAX_ENTRY_BYTES, blob_hash};
use szn_model::conformance::{self, T0, id_of, test_release};
use szn_model::store::*;
use szn_model::*;
use szn_vectors::{array, bytes, load, text};

#[test]
fn entry_store() {
    let s = TestStore::new();
    conformance::entry_store(&s.store, &s.store);
}

#[test]
fn blob_store() {
    let s = TestStore::new();
    conformance::blob_store(&s.store);
    // Pieces are compressed when that helps: a 3 MiB run of zeros takes little room.
    let zeros = vec![0u8; 3 << 20];
    let h = s.put(&zeros).unwrap();
    assert_eq!(s.read(&h, (2 << 20) + 5, 10).unwrap().unwrap(), vec![0u8; 10]);
    let (count, size) = s.stored_blobs().unwrap();
    assert_eq!(count, 5, "the shared test's four blobs and the zeros");
    assert!(size > 3 << 20);
}

#[test]
fn announce_source() {
    let s = TestStore::new();
    let me = user();
    let followed = ident(10);
    let trusted = ident(11);
    let unknown = ident(12);
    s.set_identity(&me.key()).unwrap();
    s.follow(&followed.key()).unwrap();
    s.set_mirror(true).unwrap();

    // My record with a TOC; a followed key's trust of `trusted`; trusted and unknown records.
    let mine = cd("Mine", &[1, 2], &[0, 3000]);
    let toc = mine.discs[0].cd.as_ref().unwrap().toc_id().unwrap();
    let theirs = digital("Theirs", &[3, 4]);
    let stranger = digital("Stranger", &[5]);
    for id in [&me, &followed, &trusted, &unknown] {
        s.add(&id.device_entry(T0));
    }
    s.add(&me.sign(T0 + 1, release(mine.clone())));
    s.add(&followed.sign(T0 + 2, EntryBody::Trust(Trust { key: trusted.key(), note: None })));
    s.add(&trusted.sign(T0 + 3, release(theirs.clone())));
    s.add(&unknown.sign(T0 + 4, release(stranger.clone())));

    // Tracks held: track 1 in a shared folder, track 3 in the download store, track 5 (unknown author's version)
    // in a shared folder, track 2 only in a folder that is not shared.
    let shared = s.add_root(std::path::Path::new("/music"), true).unwrap();
    let private = s.add_root(std::path::Path::new("/private"), false).unwrap();
    let file = |root, name: &str, n: u8| {
        let f = szn_store::LibraryFile {
            root,
            path: name.into(),
            member: None,
            name: None,
            size: 10,
            mtime_ms: 1,
            crc32: None,
            blake3: None,
            audio_hash: None,
        };
        let id = s.put_file(&f, 1).unwrap();
        let t = szn_store::TrackLocation {
            start: 0,
            stop: None,
            pcm_id: PcmId([n; 32]),
            format: PcmFormat::CD,
            frames: 1000,
        };
        s.set_tracks(id, &[t]).unwrap();
    };
    file(shared, "a.flac", 1);
    file(private, "b.flac", 2);
    file(shared, "e.flac", 5);
    s.set_download_track(&PcmId([3; 32]), true).unwrap();
    s.touch_version(&ver(&theirs)).unwrap();

    conformance::announce_source(
        &s.store,
        &[
            Announce::Mirror,
            Announce::Feed { author: me.key(), class: FeedClass::Own },
            Announce::Feed { author: followed.key(), class: FeedClass::Followed },
            Announce::Feed { author: trusted.key(), class: FeedClass::Other },
            Announce::Toc(toc),
            Announce::Version { id: ver(&mine), last_used_ms: 0 },
            Announce::Version { id: ver(&theirs), last_used_ms: s.now() },
        ],
    );

    // Without mirror mode, and once the folder is no longer shared and the download is gone, only feeds and TOCs.
    s.set_mirror(false).unwrap();
    s.add_root(std::path::Path::new("/music"), false).unwrap();
    s.set_download_track(&PcmId([3; 32]), false).unwrap();
    let got = s.announces().unwrap();
    assert_eq!(got.len(), 4, "{got:?}");
    assert!(got.iter().all(|a| matches!(a, Announce::Feed { .. } | Announce::Toc(_))));
}

/// cbor_reject.json: every reject is refused with `Rejected(Encoding)` and not stored.
#[test]
fn cbor_rejects_through_insert() {
    let s = TestStore::new();
    let v = load("cbor_reject.json");
    let sig = Signature([0; 64]);
    for case in array(&v["reject"]) {
        let e = SignedEntry { entry_bytes: bytes(&case["entry_bytes"]), sig };
        assert_eq!(s.insert(&e).unwrap(), InsertOutcome::Rejected(RejectReason::Encoding), "{}", text(&case["name"]));
        assert_eq!(s.state(&id_of(&e)).unwrap(), EntryState::Unknown);
    }
    assert_eq!(array(&v["reject"]).len(), 21);
}

#[test]
fn signature_and_size() {
    let s = TestStore::new();
    let a = user();
    let d = a.device_entry(T0);
    let mut bad = d.clone();
    bad.sig.0[0] ^= 1;
    assert_eq!(s.insert(&bad).unwrap(), InsertOutcome::Rejected(RejectReason::Signature));
    assert_eq!(s.state(&id_of(&bad)).unwrap(), EntryState::Unknown);
    // Signed by another key than `signer`.
    let forged = ident(10).root.sign_entry_bytes(d.entry_bytes.clone());
    assert_eq!(s.insert(&forged).unwrap(), InsertOutcome::Rejected(RejectReason::Signature));
    // Over 256 KiB: refused before anything else.
    let big = SignedEntry { entry_bytes: vec![0xa0; MAX_ENTRY_BYTES + 1], sig: d.sig };
    assert_eq!(s.insert(&big).unwrap(), InsertOutcome::Rejected(RejectReason::TooLarge));
    assert_eq!(s.insert(&d).unwrap(), InsertOutcome::Stored);
}

/// entries.json: each entry is valid on its own with the device entries; both revokes revoke the device key, so
/// inserted together only the entries in their keep lists stay valid. Inserted in stages: without the revokes all
/// are valid and come back byte-exact; after `revoke (keep)` only its inline list stays valid; after `revoke
/// (keep_blob)` without its blob the rest wait for it; once the blob arrives, the digital release it lists is valid
/// again and the rest are revoked (bytes kept, not in the sync set).
#[test]
fn entries_vectors_through_insert() {
    use szn_store::Status::*;
    let s = TestStore::new();
    let v = load("entries.json");
    let mut keep_blob = None;
    for b in array(&v["blobs"]) {
        let data = bytes(&b["bytes"]);
        if text(&b["name"]).starts_with("keep list") {
            keep_blob = Some(data);
        } else {
            assert_eq!(s.put(&data).unwrap(), blob_hash(&data));
        }
    }
    let entries: Vec<(String, SignedEntry)> = array(&v["entries"])
        .iter()
        .map(|e| (text(&e["name"]).to_string(), SignedEntry::from_wire(&bytes(&e["wire"])).unwrap()))
        .collect();
    let by_name = |n: &str| entries.iter().find(|(name, _)| name == n).map(|(_, e)| e.clone()).unwrap();
    let status = |e: &SignedEntry| s.entry_info(&id_of(e)).unwrap().unwrap().status;
    let others: Vec<SignedEntry> =
        entries.iter().filter(|(n, _)| !n.starts_with("revoke")).map(|(_, e)| e.clone()).rev().collect();
    for o in s.insert_all(&others).unwrap() {
        assert_eq!(o, InsertOutcome::Stored);
    }
    for (name, e) in entries.iter().filter(|(n, _)| !n.starts_with("revoke")) {
        assert_eq!(status(e), Valid, "{name}");
        assert_eq!(EntryStore::get(&*s, &id_of(e)).unwrap().as_ref(), Some(e), "{name}");
        let b = s.bundle(&[id_of(e)]).unwrap();
        assert_eq!(b.entries, std::slice::from_ref(e), "{name}");
        let keys =
            if text(&array(&v["entries"]).iter().find(|x| text(&x["name"]) == name).unwrap()["signer"]) == "device" {
                2
            } else {
                0
            };
        assert_eq!(b.key_entries.len(), keys, "{name}");
    }
    let kept_inline = ["release (cd)", "note (metadata)"];
    let keep_hash = blob_hash(keep_blob.as_ref().unwrap());
    assert_eq!(s.insert(&by_name("revoke (keep)")).unwrap(), InsertOutcome::Stored);
    for (name, e) in entries.iter().filter(|(n, _)| !n.starts_with("revoke") && !n.starts_with("device")) {
        let want = if kept_inline.contains(&name.as_str()) { Valid } else { Revoked };
        assert_eq!(status(e), want, "{name}");
    }
    assert_eq!(s.insert(&by_name("revoke (keep_blob)")).unwrap(), InsertOutcome::Stored);
    for (name, e) in entries.iter().filter(|(n, _)| !n.starts_with("revoke") && !n.starts_with("device")) {
        let want = if kept_inline.contains(&name.as_str()) {
            Valid
        } else {
            Pending(PendingReason::WaitingForKeepList(keep_hash))
        };
        assert_eq!(status(e), want, "{name}");
    }
    let keep_blob = keep_blob.unwrap();
    s.put(&keep_blob).unwrap();
    for (name, e) in entries.iter().filter(|(n, _)| !n.starts_with("device")) {
        let want = if name.starts_with("revoke") || kept_inline.contains(&name.as_str()) || name == "release (digital)"
        {
            Valid
        } else {
            Revoked
        };
        assert_eq!(status(e), want, "{name}");
        assert_eq!(EntryStore::get(&*s, &id_of(e)).unwrap().is_some(), want == Valid, "{name}");
        // A revoked entry counts as invalid for sync (never fetched again); its bytes stay for a later revoke.
        let state = if want == Valid { EntryState::Held } else { EntryState::Invalid };
        assert_eq!(s.state(&id_of(e)).unwrap(), state, "{name}");
    }
    let author = s.entry_info(&id_of(&by_name("device"))).unwrap().unwrap().author;
    let held: Vec<EntryId> = s.sync_items(&[author]).unwrap().iter().map(|i| i.id).collect();
    assert_eq!(held.len(), 2 + 2 + 3, "devices, revokes, kept entries");
    // The bundle of a kept entry carries both revokes and the keep-list blob.
    let b = s.bundle(&[id_of(&by_name("release (digital)"))]).unwrap();
    assert_eq!(b.key_entries.len(), 4);
    assert!(b.blobs.contains(&blob_hash(&keep_blob)));
}

#[test]
fn find_pages_and_limit() {
    let s = TestStore::new();
    let x = PcmId([0x77; 32]);
    let mut ids = Vec::new();
    for n in 0..5u8 {
        let a = ident(20 + n);
        s.add(&a.device_entry(T0));
        let r = test_release(&format!("R{n}"), &[x, PcmId([n; 32])], None, &[]);
        ids.push(s.add(&a.sign(T0 + 1, release(r))));
    }
    ids.sort();
    let mut q = FindQuery { keys: FindKeys::Tracks(vec![x]), authors_first: vec![], cursor: None, limit: 2 };
    let mut got = Vec::new();
    loop {
        let p = s.find(&q).unwrap();
        assert!(p.bundle.entries.len() <= 2);
        got.extend(p.bundle.entries.iter().map(id_of));
        match p.cursor {
            Some(c) => q.cursor = Some(c),
            None => break,
        }
    }
    assert_eq!(got, ids);
    // A malformed cursor is an error; a limit over 200 is cut to 200.
    q.cursor = Some(vec![1, 2, 3]);
    assert!(s.find(&q).is_err());
    q.cursor = None;
    q.limit = 1000;
    assert_eq!(s.find(&q).unwrap().bundle.entries.len(), 5);
    assert_eq!(szn_store::FIND_LIMIT, 200);
}
