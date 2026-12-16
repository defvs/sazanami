//! SPEC §5 validity: a passing and a failing case for each rule, the release conditions, clocks and registers, keep
//! lists (keep-list blobs arriving late), on hand-made entries signed with the entries.json test keys.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::*;
use szn_model::cbor::{self, Value};
use szn_model::codec::{self, DecodeError, MAX_ENTRY_BYTES, encode_keep_list};
use szn_model::keys::{self, SecretKey};
use szn_model::validity::{
    DeviceStatus, KeyState, Register, TargetInfo, Verdict, active, check_release, evaluate, signing_ts,
};
use szn_model::*;
use szn_vectors::load;

const NOW: u64 = T0 + 1_000_000;

struct Keys {
    root: SecretKey,
    device: SecretKey,
    other: SecretKey,
}

fn keys() -> Keys {
    let [root, device, other] = seeds();
    Keys { root, device, other }
}

fn entry(author: &SecretKey, signer: &SecretKey, ts: u64, body: EntryBody) -> Entry {
    Entry { v: 1, author: author.public(), signer: signer.public(), ts, body }
}

fn id(e: &Entry) -> EntryId {
    entry_id(&e.encode().unwrap())
}

fn device_entry(k: &Keys, ts: u64) -> Entry {
    entry(&k.root, &k.root, ts, EntryBody::Device(Device { key: k.device.public(), label: None }))
}

fn trust(k: &Keys, ts: u64) -> Entry {
    entry(&k.root, &k.device, ts, EntryBody::Trust(Trust { key: k.other.public(), note: None }))
}

fn revoke(k: &Keys, ts: u64, keep: Option<Vec<EntryId>>, keep_blob: Option<BlobHash>) -> Entry {
    entry(&k.root, &k.root, ts, EntryBody::Revoke(Revoke { key: k.device.public(), keep, keep_blob }))
}

/// The key state after the root authorised the device.
fn with_device(k: &Keys) -> KeyState {
    let mut s = KeyState::new(k.root.public());
    let d = device_entry(k, T0);
    s.add(id(&d), &d);
    s
}

fn eval(e: &Entry, s: &KeyState) -> Verdict {
    evaluate(e, &id(e), s, None, NOW)
}

#[test]
fn rule1_size_encoding_signature() {
    let k = keys();
    let e = trust(&k, T0);
    let signed = k.device.sign_entry(&e).unwrap();
    assert!(keys::verify(&e.signer, &keys::signing_input(&signed.entry_bytes), &signed.sig));
    let mut flipped = signed.clone();
    flipped.sig.0[0] ^= 1;
    assert!(!keys::verify(&e.signer, &keys::signing_input(&flipped.entry_bytes), &flipped.sig));
    // Signed by the root where the entry names the device as signer.
    let by_root = k.root.sign_entry(&e).unwrap();
    assert!(!keys::verify(&e.signer, &keys::signing_input(&by_root.entry_bytes), &by_root.sig));

    // Size: a release whose comment brings the entry to exactly 256 KiB passes, one byte more does not.
    let base = load("entries.json");
    let mut r = cd_release(&base);
    r.comment = Some(String::new());
    let small = entry(&k.root, &k.device, T0, EntryBody::Release(Box::new(r.clone()))).encode().unwrap().len();
    // The comment's text head grows from 1 to 5 bytes past 65535 characters.
    r.comment = Some("x".repeat(MAX_ENTRY_BYTES - small - 4));
    let at_limit = entry(&k.root, &k.device, T0, EntryBody::Release(Box::new(r.clone()))).encode().unwrap();
    assert_eq!(at_limit.len(), MAX_ENTRY_BYTES);
    assert!(decode_entry(&at_limit).is_ok());
    r.comment = Some("x".repeat(MAX_ENTRY_BYTES - small - 3));
    let over = entry(&k.root, &k.device, T0, EntryBody::Release(Box::new(r))).encode().unwrap();
    assert_eq!(decode_envelope(&over), Err(DecodeError::TooLarge));
    // Encoding: covered by cbor_reject.json; a valid CBOR value that is not an entry map is also refused.
    assert!(matches!(decode_envelope(&cbor::encode(&Value::Array(vec![]))), Err(DecodeError::Shape(_))));
    let no_body = cbor::encode(&Value::Map(vec![("v".into(), Value::Uint(1))]));
    assert!(matches!(decode_envelope(&no_body), Err(DecodeError::Shape(_))));
}

/// An entry map with any `v`, `type` and body, encoded by hand.
fn raw_entry(v: u64, author: &SecretKey, signer: &SecretKey, type_name: &str, body: Value) -> Vec<u8> {
    cbor::encode(&Value::Map(vec![
        ("v".into(), Value::Uint(v)),
        ("author".into(), Value::bytes(author.public().0)),
        ("signer".into(), Value::bytes(signer.public().0)),
        ("ts".into(), Value::Uint(T0 + 5)),
        ("type".into(), Value::text(type_name)),
        ("body".into(), body),
    ]))
}

#[test]
fn rule2_other_v_is_uninterpreted() {
    let k = keys();
    let s = with_device(&k);
    let body = Value::Map(vec![("key".into(), Value::bytes(k.other.public().0))]);
    let v1 = decode_entry(&raw_entry(1, &k.root, &k.device, "trust", body.clone())).unwrap();
    assert_eq!(eval(&v1, &s), Verdict::Valid);
    let bytes2 = raw_entry(2, &k.root, &k.device, "trust", body.clone());
    let v2 = decode_entry(&bytes2).unwrap();
    assert_eq!(v2.body, EntryBody::Uninterpreted { type_name: "trust".into() });
    assert_eq!(evaluate(&v2, &entry_id(&bytes2), &s, None, NOW), Verdict::Uninterpreted);
    // A v 2 body is not checked against the v 1 schema.
    let odd = decode_entry(&raw_entry(2, &k.root, &k.device, "trust", Value::Map(vec![]))).unwrap();
    assert_eq!(evaluate(&odd, &EntryId([1; 32]), &s, None, NOW), Verdict::Uninterpreted);
    // Rule 3 still holds for other v: a v 2 entry of a device-signed type signed by the root.
    let by_root = decode_entry(&raw_entry(2, &k.root, &k.root, "trust", body)).unwrap();
    assert!(matches!(evaluate(&by_root, &EntryId([2; 32]), &s, None, NOW), Verdict::Invalid(_)));
}

#[test]
fn rule3_signer_role() {
    let k = keys();
    let s = with_device(&k);
    assert_eq!(eval(&device_entry(&k, T0 + 1), &s), Verdict::Valid);
    let dev_by_device = entry(&k.root, &k.device, T0, EntryBody::Device(Device { key: k.other.public(), label: None }));
    assert!(matches!(eval(&dev_by_device, &s), Verdict::Invalid(_)));
    let revoke_by_device = Entry { signer: k.device.public(), ..revoke(&k, T0, None, None) };
    assert!(matches!(eval(&revoke_by_device, &s), Verdict::Invalid(_)));
    assert_eq!(eval(&trust(&k, T0), &s), Verdict::Valid);
    let trust_by_root = Entry { signer: k.root.public(), ..trust(&k, T0) };
    assert!(matches!(eval(&trust_by_root, &s), Verdict::Invalid(_)));
    // Unknown types: valid under rules 1–3 and 8, not interpreted.
    let body = Value::Map(vec![("anything".into(), Value::Bool(true))]);
    let unknown = decode_entry(&raw_entry(1, &k.root, &k.device, "playlist", body.clone())).unwrap();
    assert_eq!(evaluate(&unknown, &EntryId([3; 32]), &s, None, NOW), Verdict::Uninterpreted);
    let unknown_root = decode_entry(&raw_entry(1, &k.root, &k.root, "playlist", body.clone())).unwrap();
    assert!(matches!(evaluate(&unknown_root, &EntryId([4; 32]), &s, None, NOW), Verdict::Invalid(_)));
    // ...and rule 6: an unknown type by an unknown device waits.
    let stranger = SecretKey::from_seed(&[9; 32]);
    let by_stranger = decode_entry(&raw_entry(1, &k.root, &stranger, "playlist", body)).unwrap();
    assert_eq!(
        evaluate(&by_stranger, &EntryId([5; 32]), &s, None, NOW),
        Verdict::Pending(PendingReason::UnknownDevice)
    );
}

#[test]
fn rule4_key_is_not_the_author() {
    let k = keys();
    let s = with_device(&k);
    let own = entry(&k.root, &k.root, T0, EntryBody::Device(Device { key: k.root.public(), label: None }));
    assert!(matches!(eval(&own, &s), Verdict::Invalid(_)));
    let rev =
        entry(&k.root, &k.root, T0, EntryBody::Revoke(Revoke { key: k.root.public(), keep: None, keep_blob: None }));
    assert!(matches!(eval(&rev, &s), Verdict::Invalid(_)));
    assert_eq!(eval(&revoke(&k, T0, None, None), &s), Verdict::Valid);
}

#[test]
fn rule5_revocation_is_permanent() {
    let k = keys();
    let mut s = with_device(&k);
    let labelled = entry(
        &k.root,
        &k.root,
        T0 + 1,
        EntryBody::Device(Device { key: k.device.public(), label: Some("laptop".into()) }),
    );
    s.add(id(&labelled), &labelled);
    assert_eq!(s.label(&k.device.public()), Some("laptop"));
    let older = entry(
        &k.root,
        &k.root,
        T0 - 1,
        EntryBody::Device(Device { key: k.device.public(), label: Some("old".into()) }),
    );
    s.add(id(&older), &older);
    assert_eq!(s.label(&k.device.public()), Some("laptop"), "the latest device entry's label");
    let t = trust(&k, T0 + 10);
    assert_eq!(eval(&t, &s), Verdict::Valid);
    let r = revoke(&k, T0 + 5, None, None);
    s.add(id(&r), &r);
    assert!(s.is_revoked(&k.device.public()));
    assert_eq!(eval(&t, &s), Verdict::Revoked, "an entry later than the revoke is not exempt");
    // A device entry after the revoke does not re-authorise the key.
    let again = device_entry(&k, T0 + 100);
    assert_eq!(eval(&again, &s), Verdict::Valid);
    s.add(id(&again), &again);
    assert_eq!(eval(&trust(&k, T0 + 200), &s), Verdict::Revoked);
}

#[test]
fn rule6_device_and_keep_lists() {
    let k = keys();
    let t1 = trust(&k, T0 + 1);
    let t2 = trust(&k, T0 + 2);
    let t3 = trust(&k, T0 + 3);
    let empty = KeyState::new(k.root.public());
    assert_eq!(eval(&t1, &empty), Verdict::Pending(PendingReason::UnknownDevice));
    // A device entry by another author does not count.
    let mut wrong = KeyState::new(k.root.public());
    let foreign = entry(&k.other, &k.other, T0, EntryBody::Device(Device { key: k.device.public(), label: None }));
    wrong.add(id(&foreign), &foreign);
    assert_eq!(eval(&t1, &wrong), Verdict::Pending(PendingReason::UnknownDevice));

    let mut s = with_device(&k);
    assert_eq!(eval(&t1, &s), Verdict::Valid);
    let r1 = revoke(&k, T0 + 10, Some(vec![id(&t1)]), None);
    s.add(id(&r1), &r1);
    assert_eq!(eval(&t1, &s), Verdict::Valid);
    assert_eq!(eval(&t2, &s), Verdict::Revoked);
    // A second revoke adds to the union of keep lists.
    let r2 = revoke(&k, T0 + 11, Some(vec![id(&t2)]), None);
    s.add(id(&r2), &r2);
    assert_eq!(eval(&t2, &s), Verdict::Valid);
    assert_eq!(eval(&t3, &s), Verdict::Revoked);

    // A keep-list blob arriving late: entries wait, then are valid or invalid.
    let list = encode_keep_list(&[id(&t3)]);
    let hash = codec::blob_hash(&list);
    let r3 = revoke(&k, T0 + 12, None, Some(hash));
    s.add(id(&r3), &r3);
    let t4 = trust(&k, T0 + 4);
    assert_eq!(s.missing_keep_blobs(), vec![hash]);
    assert_eq!(eval(&t3, &s), Verdict::Pending(PendingReason::WaitingForKeepList(hash)));
    assert_eq!(eval(&t4, &s), Verdict::Pending(PendingReason::WaitingForKeepList(hash)));
    assert_eq!(eval(&t1, &s), Verdict::Valid, "a listed entry does not wait for another revoke's blob");
    s.add_keep_blob(hash, &list);
    assert!(s.missing_keep_blobs().is_empty());
    assert_eq!(eval(&t3, &s), Verdict::Valid);
    assert_eq!(eval(&t4, &s), Verdict::Revoked);

    // A malformed keep-list blob counts as empty.
    let mut m = with_device(&k);
    let bad = b"\x81\x41\x00".to_vec();
    let r = revoke(&k, T0 + 10, None, Some(codec::blob_hash(&bad)));
    m.add(id(&r), &r);
    m.add_keep_blob(codec::blob_hash(&bad), &bad);
    assert_eq!(m.device_status(&k.device.public(), &id(&t1)), DeviceStatus::Revoked);
}

#[test]
fn rule7_retract() {
    let k = keys();
    let s = with_device(&k);
    let t = trust(&k, T0);
    let r = entry(&k.root, &k.device, T0 + 1, EntryBody::Retract(Retract { entry: id(&t) }));
    let own = TargetInfo { author: k.root.public(), type_name: "trust" };
    assert_eq!(evaluate(&r, &id(&r), &s, Some(own), NOW), Verdict::Valid);
    assert_eq!(evaluate(&r, &id(&r), &s, None, NOW), Verdict::Valid, "a retract whose target is not held");
    for type_name in ["device", "revoke", "retract"] {
        let t = TargetInfo { author: k.root.public(), type_name };
        assert!(matches!(evaluate(&r, &id(&r), &s, Some(t), NOW), Verdict::Invalid(_)), "{type_name}");
    }
    let unknown = TargetInfo { author: k.root.public(), type_name: "playlist" };
    assert_eq!(evaluate(&r, &id(&r), &s, Some(unknown), NOW), Verdict::Valid);
    let foreign = TargetInfo { author: k.other.public(), type_name: "trust" };
    assert!(matches!(evaluate(&r, &id(&r), &s, Some(foreign), NOW), Verdict::Invalid(_)));
}

#[test]
fn rule8_clock() {
    let k = keys();
    let s = with_device(&k);
    let edge = trust(&k, NOW + 10 * 60 * 1000);
    assert_eq!(eval(&edge, &s), Verdict::Valid);
    let ahead = trust(&k, NOW + 10 * 60 * 1000 + 1);
    assert_eq!(eval(&ahead, &s), Verdict::Pending(PendingReason::FromTheFuture));
    // Valid once the clock reaches ts − 10 min.
    assert_eq!(evaluate(&ahead, &id(&ahead), &s, None, NOW + 1), Verdict::Valid);
    // A device entry from the future also waits.
    let d = device_entry(&k, NOW + 3_600_000);
    assert_eq!(eval(&d, &s), Verdict::Pending(PendingReason::FromTheFuture));
}

#[test]
fn registers() {
    let k = keys();
    let other = k.other.public();
    let t = trust(&k, T0);
    let u = entry(&k.root, &k.device, T0, EntryBody::Untrust(KeyTarget { key: other }));
    let b = entry(&k.root, &k.device, T0, EntryBody::Block(Block { key: other, reason: None }));
    let ub = entry(&k.root, &k.device, T0, EntryBody::Unblock(KeyTarget { key: other }));
    let p = entry(&k.root, &k.device, T0, EntryBody::Profile(Profile { name: "x".into(), about: None, avatar: None }));
    assert_eq!(Register::of(&t.body), Some(Register::Trust(other)));
    assert_eq!(Register::of(&u.body), Some(Register::Trust(other)));
    assert_eq!(Register::of(&b.body), Some(Register::Block(other)));
    assert_eq!(Register::of(&ub.body), Some(Register::Block(other)));
    assert_eq!(Register::of(&p.body), Some(Register::Profile));
    assert_eq!(Register::of(&device_entry(&k, T0).body), None);
    assert_ne!(
        Register::of(&t.body),
        Register::of(&trust(&Keys { other: SecretKey::from_seed(&[1; 32]), ..keys() }, T0).body)
    );

    // The highest (ts, entry_id) wins; on equal ts the bytewise greater ID.
    let (a, z) = (EntryId([0x10; 32]), EntryId([0xf0; 32]));
    assert_eq!(active([(5, z), (6, a)]), Some((6, a)));
    assert_eq!(active([(6, a), (6, z)]), Some((6, z)));
    assert_eq!(active([]), None);
    // trust then untrust at the same ts: the greater ID is active.
    let (it, iu) = (id(&t), id(&u));
    assert_eq!(active([(T0, it), (T0, iu)]).unwrap().1, it.max(iu));

    assert_eq!(signing_ts(100, []), 100);
    assert_eq!(signing_ts(100, [50, 99]), 100);
    assert_eq!(signing_ts(100, [100]), 101);
    assert_eq!(signing_ts(100, [250, 7]), 251);
}

fn bad(r: &Release, what: &str) {
    let e = check_release(r).expect_err(what);
    eprintln!("{what}: {e}");
}

#[test]
fn release_conditions() {
    let v = load("entries.json");
    let cd = cd_release(&v);
    let dig = digital_release(&v);
    check_release(&cd).unwrap();
    check_release(&dig).unwrap();

    // Discs.
    let mut r = cd.clone();
    r.discs.clear();
    bad(&r, "no disc");
    let mut r = cd.clone();
    r.discs[0].n = 2;
    bad(&r, "disc numbers from 2");
    let mut r = cd.clone();
    r.discs.push(r.discs[0].clone());
    bad(&r, "disc 1 twice");
    r.discs[1].n = 2;
    bad(&r, "the same track paths on two discs");
    r.discs[1].tracks.iter_mut().for_each(|t| t.path = t.path.as_ref().map(|p| format!("Disc 2/{p}")));
    check_release(&r).unwrap();
    let mut r = dig.clone();
    let mut pathless = dig.discs[0].clone();
    pathless.tracks.iter_mut().for_each(|t| t.path = None);
    r.discs = (1..=100).map(|n| Disc { n, ..pathless.clone() }).collect();
    bad(&r, "100 discs");
    r.discs.pop();
    check_release(&r).unwrap();

    // Tracks.
    let mut r = cd.clone();
    r.discs[0].tracks.swap(0, 1);
    bad(&r, "track numbers decreasing");
    let mut r = dig.clone();
    r.discs[0].tracks[1].n = 1;
    bad(&r, "track 1 twice");
    let mut r = dig.clone();
    let t = r.discs[0].tracks[0].clone();
    r.discs[0].tracks = (1..=1000).map(|n| Track { n, path: None, ..t.clone() }).collect();
    bad(&r, "1000 tracks");
    r.discs[0].tracks.pop();
    check_release(&r).unwrap();
    let mut r = dig.clone();
    r.discs[0].tracks.clear();
    bad(&r, "a disc without tracks");
    let mut r = dig.clone();
    r.discs[0].tracks[0].n = 0;
    bad(&r, "track 0 on a disc without cd");
    // Track 0 (HTOA) on a cd disc, without AccurateRip values.
    let mut r = cd.clone();
    let mut htoa = r.discs[0].tracks[0].clone();
    htoa.n = 0;
    htoa.path = s("00. HTOA.flac");
    htoa.ar1 = None;
    htoa.ar2 = None;
    r.discs[0].tracks.insert(0, htoa);
    check_release(&r).unwrap();
    r.discs[0].tracks[0].ar2 = Some(1);
    bad(&r, "ar2 on track 0");

    // cd and digital presence.
    let mut r = cd.clone();
    r.discs[0].cd = None;
    bad(&r, "cd release without cd");
    let mut r = dig.clone();
    r.discs[0].cd = cd.discs[0].cd.clone();
    bad(&r, "cd on a digital release");
    let mut r = dig.clone();
    r.digital = None;
    bad(&r, "digital release without digital");
    let mut r = cd.clone();
    r.digital = dig.digital.clone();
    bad(&r, "digital on a cd release");
    let mut r = dig.clone();
    r.kind = ReleaseKind::Vinyl;
    r.digital = None;
    check_release(&r).unwrap();

    // TOC: every track n ≥ 1 is an audio track.
    let mut r = cd.clone();
    r.discs[0].cd.as_mut().unwrap().toc[2].audio = false;
    bad(&r, "track 3 is a data track");
    let mut r = cd.clone();
    r.discs[0].cd.as_mut().unwrap().toc.pop();
    bad(&r, "track 3 not in the TOC");
    let mut r = cd.clone();
    r.discs[0].cd.as_mut().unwrap().toc.push(TocEntry { n: 4, lba: 40, audio: false });
    check_release(&r).unwrap();
    r.discs[0].cd.as_mut().unwrap().toc[3].n = 3;
    bad(&r, "TOC numbers not increasing");
    let mut r = cd.clone();
    r.discs[0].cd.as_mut().unwrap().toc.push(TocEntry { n: 100, lba: 40, audio: false });
    bad(&r, "TOC number 100");

    // Formats.
    for (what, f) in [
        ("rate 0", (|t: &mut Track| t.rate = 0) as fn(&mut Track)),
        ("20 bits", |t| t.bits = 20),
        ("3 channels", |t| t.channels = 3),
        ("0 channels", |t| t.channels = 0),
        ("0 frames", |t| t.frames = 0),
    ] {
        let mut r = dig.clone();
        f(&mut r.discs[0].tracks[0]);
        bad(&r, what);
    }
    let mut r = dig.clone();
    r.discs[0].tracks[0].bits = 16;
    r.discs[0].tracks[0].channels = 1;
    check_release(&r).unwrap();
    // CD values only on CD audio.
    let mut r = dig.clone();
    r.discs[0].tracks[0].crc32 = Some(1);
    bad(&r, "crc32 on a digital release");
    let mut r = cd.clone();
    r.discs[0].tracks[0].rate = 48000;
    bad(&r, "crc32 on a 48 kHz track of a cd release");

    // Paths.
    let mut r = cd.clone();
    r.folder = "a/b".into();
    bad(&r, "folder of two components");
    let mut r = cd.clone();
    r.container.as_mut().unwrap().zip = "CON.zip".into();
    bad(&r, "reserved zip name");
    let mut r = cd.clone();
    r.container.as_mut().unwrap().root = s("x.");
    bad(&r, "root ending in a dot");
    let mut r = cd.clone();
    r.discs[0].tracks[0].path = s("../x.flac");
    bad(&r, "track path with ..");
    let mut r = cd.clone();
    r.files[0].path = s("a\\b.log");
    bad(&r, "file path with a backslash");
    let mut r = cd.clone();
    r.files[0].path = None;
    bad(&r, "log without a path");
    let mut r = cd.clone();
    r.files[5].path = s("tags.cbor");
    bad(&r, "tags with a path");
    let mut r = cd.clone();
    r.files.push(r.files[6].clone());
    bad(&r, "two thumbs");
    // Collisions.
    let mut r = cd.clone();
    r.files[3].path = r.discs[0].tracks[0].path.clone();
    bad(&r, "a file path equal to a track path");
    let mut r = cd.clone();
    r.files[3].path = s("scans/back.JPG");
    bad(&r, "two paths equal after case folding");
    let mut r = cd.clone();
    r.files[3].path = s("Scans");
    bad(&r, "a path that is a folder of another");
    let mut r = cd.clone();
    r.discs[0].cd.as_mut().unwrap().layout = DiscLayout::Tracks;
    for t in &mut r.discs[0].tracks {
        t.path = s("image.flac");
    }
    bad(&r, "track files sharing a path");
    r.discs[0].cd.as_mut().unwrap().layout = DiscLayout::Image;
    check_release(&r).unwrap();

    // Files.
    let mut r = dig.clone();
    let f = r.files[0].clone();
    r.files = (0..10_000).map(|i| ReleaseFile { path: Some(format!("s/{i}.png")), ..f.clone() }).collect();
    check_release(&r).unwrap();
    r.files.push(ReleaseFile { path: s("s/x.png"), ..f });
    bad(&r, "10,001 files");
}

#[test]
fn release_body_must_fit() {
    // A known type whose body does not fit is invalid, not rejected.
    let k = keys();
    let body = Value::Map(vec![("key".into(), Value::bytes([1; 31]))]);
    let e = raw_entry(1, &k.root, &k.device, "trust", body);
    assert!(matches!(decode_entry(&e), Err(codec::EntryDecodeError::Body(_))));
    let target = Value::Map(vec![("entry".into(), Value::bytes([1; 32])), ("toc".into(), Value::bytes([2; 32]))]);
    let note = Value::Map(vec![("kind".into(), Value::text("comment")), ("target".into(), target)]);
    assert!(matches!(
        decode_entry(&raw_entry(1, &k.root, &k.device, "note", note)),
        Err(codec::EntryDecodeError::Body(_))
    ));
    // An unknown note kind or target variant is not interpreted.
    for (kind, tk) in [("rating", "entry"), ("comment", "artist")] {
        let target = Value::Map(vec![(tk.into(), Value::bytes([1; 32]))]);
        let note = Value::Map(vec![("kind".into(), Value::text(kind)), ("target".into(), target)]);
        let e = decode_entry(&raw_entry(1, &k.root, &k.device, "note", note)).unwrap();
        assert_eq!(e.body, EntryBody::Uninterpreted { type_name: "note".into() });
    }
    // An unknown file role and release kind read as other.
    let v = load("entries.json");
    let mut r = digital_release(&v);
    r.kind = ReleaseKind::Other;
    r.digital = None;
    let mut value = codec::body_value(&EntryBody::Release(Box::new(r.clone()))).unwrap();
    let Value::Map(items) = &mut value else { unreachable!() };
    for (key, v) in items.iter_mut() {
        if key == "kind" {
            *v = Value::text("minidisc");
        }
        if key == "files"
            && let Value::Array(files) = v
            && let Value::Map(f) = &mut files[0]
        {
            f.iter_mut().filter(|(k, _)| k == "role").for_each(|(_, v)| *v = Value::text("poster"));
        }
    }
    let e = decode_entry(&raw_entry(1, &k.root, &k.device, "release", value)).unwrap();
    r.files[0].role = FileRole::Other;
    assert_eq!(e.body, EntryBody::Release(Box::new(r)));
    // Integers that do not fit their field make the body invalid.
    let mut value = codec::body_value(&EntryBody::Release(Box::new(digital_release(&v)))).unwrap();
    let Value::Map(items) = &mut value else { unreachable!() };
    for (key, v) in items.iter_mut() {
        if key == "discs"
            && let Value::Array(d) = v
            && let Value::Map(d) = &mut d[0]
        {
            d.iter_mut().filter(|(k, _)| k == "n").for_each(|(_, v)| *v = Value::Uint(1 << 40));
        }
    }
    assert!(matches!(
        decode_entry(&raw_entry(1, &k.root, &k.device, "release", value)),
        Err(codec::EntryDecodeError::Body(_))
    ));
}
