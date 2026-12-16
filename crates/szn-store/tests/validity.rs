//! SPEC §5 validity inside the store: entries arriving before their keys, revokes with inline and late keep lists,
//! the clock rule, retracts, supersede, uninterpreted entries and refusals. Each case checks the status, the sync
//! set and what the views show.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::*;
use szn_model::cbor::{self, Value};
use szn_model::codec::{blob_hash, encode_keep_list};
use szn_model::conformance::{T0, TestIdentity, id_of};
use szn_model::keys::SecretKey;
use szn_model::store::*;
use szn_model::validity::CLOCK_SLACK_MS;
use szn_model::*;
use szn_store::Status::{self, *};

fn status(s: &TestStore, e: &SignedEntry) -> Status {
    s.entry_info(&id_of(e)).unwrap().unwrap().status
}

fn synced(s: &TestStore, a: &TestIdentity) -> Vec<EntryId> {
    s.sync_items(&[a.key()]).unwrap().into_iter().map(|i| i.id).collect()
}

fn revoke(a: &TestIdentity, ts: u64, keep: Option<Vec<EntryId>>, keep_blob: Option<BlobHash>) -> SignedEntry {
    a.sign(ts, EntryBody::Revoke(Revoke { key: a.device.public(), keep, keep_blob }))
}

fn retract(a: &TestIdentity, ts: u64, target: &SignedEntry) -> SignedEntry {
    a.sign(ts, EntryBody::Retract(Retract { entry: id_of(target) }))
}

fn superseding(title: &str, tracks: &[u8], old: &SignedEntry) -> EntryBody {
    let mut r = digital(title, tracks);
    r.supersedes = Some(id_of(old));
    release(r)
}

/// An entry map built by hand: for types and versions the typed encoder does not write.
fn raw(signer: &SecretKey, author: &PublicKey, ts: u64, v: u64, type_name: &str) -> SignedEntry {
    let m = Value::Map(vec![
        ("v".into(), Value::Uint(v)),
        ("author".into(), Value::Bytes(author.0.to_vec())),
        ("signer".into(), Value::Bytes(signer.public().0.to_vec())),
        ("ts".into(), Value::Uint(ts)),
        ("type".into(), Value::Text(type_name.into())),
        ("body".into(), Value::Map(vec![("x".into(), Value::Uint(1))])),
    ]);
    signer.sign_entry_bytes(cbor::encode(&m))
}

#[test]
fn entries_before_their_device() {
    let s = TestStore::new();
    let a = user();
    let r = a.sign(T0 + 1, release(digital("Early", &[1, 2])));
    assert_eq!(s.insert(&r).unwrap(), InsertOutcome::Pending(PendingReason::UnknownDevice));
    assert_eq!(status(&s, &r), Pending(PendingReason::UnknownDevice));
    assert_eq!(s.state(&id_of(&r)).unwrap(), EntryState::Held);
    assert!(synced(&s, &a).is_empty());
    assert!(!s.is_visible(&id_of(&r)).unwrap());
    assert!(s.search("early", 10).unwrap().is_empty());
    // The device entry arrives: the release becomes valid and shows.
    let d = a.device_entry(T0);
    s.add(&d);
    assert_eq!(status(&s, &r), Valid);
    assert_eq!(synced(&s, &a).len(), 2);
    assert!(s.is_visible(&id_of(&r)).unwrap());
    assert_eq!(s.search("early", 10).unwrap().len(), 1);
    // A device entry signed by the device key itself is rejected and leaves no trace (rule 3; security review H1); one
    // naming the root is invalid (rule 4).
    let self_signed = a.device.sign_entry_bytes(
        Entry {
            v: 1,
            author: a.key(),
            signer: a.device.public(),
            ts: T0 + 2,
            body: EntryBody::Device(Device { key: ident(10).device.public(), label: None }),
        }
        .encode()
        .unwrap(),
    );
    assert_eq!(s.insert(&self_signed).unwrap(), InsertOutcome::Rejected(RejectReason::Signature));
    assert_eq!(s.state(&id_of(&self_signed)).unwrap(), EntryState::Unknown);
    let root_key = a.sign(T0 + 3, EntryBody::Device(Device { key: a.key(), label: None }));
    assert!(matches!(s.insert(&root_key).unwrap(), InsertOutcome::Invalid(_)));
}

#[test]
fn revoke_with_inline_keep_list() {
    let s = TestStore::new();
    let a = user();
    let b = key3();
    s.set_identity(&a.key()).unwrap();
    s.add(&a.device_entry(T0));
    s.add(&b.device_entry(T0));
    let r1 = a.sign(T0 + 1, release(digital("Kept", &[1])));
    let r2 = a.sign(T0 + 2, release(digital("Dropped", &[2])));
    let t = a.sign(T0 + 3, EntryBody::Trust(Trust { key: b.key(), note: None }));
    for e in [&r1, &r2, &t] {
        s.add(e);
    }
    assert!(s.trust_sets().unwrap().trusted.contains(&b.key()));
    let rv = revoke(&a, T0 + 10, Some(vec![id_of(&r1)]), None);
    s.add(&rv);
    assert_eq!(status(&s, &r1), Valid);
    assert_eq!(status(&s, &r2), Revoked);
    assert_eq!(status(&s, &t), Revoked);
    assert!(s.is_visible(&id_of(&r1)).unwrap());
    assert!(!s.is_visible(&id_of(&r2)).unwrap());
    assert!(!s.trust_sets().unwrap().trusted.contains(&b.key()), "derived views follow the revoke");
    assert_eq!(s.state(&id_of(&r2)).unwrap(), EntryState::Invalid);
    assert_eq!(EntryStore::get(&*s, &id_of(&r2)).unwrap(), None);
    assert!(s.entry(&id_of(&r2)).unwrap().is_some(), "a revoked entry's bytes stay");
    // Revocation ignores timestamps and is permanent: a new entry by the device, and a later device entry for it.
    let late = a.sign(T0 + 20, release(digital("Late", &[3])));
    assert!(matches!(s.insert(&late).unwrap(), InsertOutcome::Invalid(_)));
    s.add(&a.sign(T0 + 30, EntryBody::Device(Device { key: a.device.public(), label: Some("again".into()) })));
    assert_eq!(status(&s, &late), Revoked);
    assert_eq!(status(&s, &r2), Revoked);
    // A second revoke's keep list is added to the first's (the union).
    s.add(&revoke(&a, T0 + 40, Some(vec![id_of(&r2), id_of(&t)]), None));
    assert_eq!(status(&s, &r2), Valid);
    assert_eq!(status(&s, &t), Valid);
    assert!(s.trust_sets().unwrap().trusted.contains(&b.key()));
    assert_eq!(status(&s, &late), Revoked);
    // Entries in the sync set: 2 device entries, 2 revokes, r1, r2, t.
    assert_eq!(synced(&s, &a).len(), 7);
}

#[test]
fn revoke_with_late_keep_list_blob() {
    let s = TestStore::new();
    let a = ident(10);
    s.add(&a.device_entry(T0));
    let r1 = a.sign(T0 + 1, release(digital("One", &[1])));
    let r2 = a.sign(T0 + 2, release(digital("Two", &[2])));
    s.add(&r1);
    s.add(&r2);
    let list = encode_keep_list(&[id_of(&r2)]);
    let h = blob_hash(&list);
    let rv = revoke(&a, T0 + 3, None, Some(h));
    s.add(&rv);
    for e in [&r1, &r2] {
        assert_eq!(status(&s, e), Pending(PendingReason::WaitingForKeepList(h)));
        assert_eq!(s.state(&id_of(e)).unwrap(), EntryState::Held);
    }
    assert_eq!(synced(&s, &a), [id_of(&a.device_entry(T0)), id_of(&rv)]);
    // An entry signed later by the revoked device also waits for the list.
    let r3 = a.sign(T0 + 4, release(digital("Three", &[3])));
    assert_eq!(s.insert(&r3).unwrap(), InsertOutcome::Pending(PendingReason::WaitingForKeepList(h)));
    // The blob arrives through `BlobStore::put`.
    assert_eq!(s.put(&list).unwrap(), h);
    assert_eq!(status(&s, &r1), Revoked);
    assert_eq!(status(&s, &r2), Valid);
    assert_eq!(status(&s, &r3), Revoked);
    assert!(s.is_visible(&id_of(&r2)).unwrap());
    // The bundle of a kept entry carries the revoke and its keep list.
    let b = s.bundle(&[id_of(&r2)]).unwrap();
    assert_eq!(b.key_entries.len(), 2);
    assert!(b.blobs.contains(&h));
}

#[test]
fn keep_list_blob_that_is_not_a_list_keeps_nothing() {
    let s = TestStore::new();
    let a = ident(11);
    s.add(&a.device_entry(T0));
    let r = a.sign(T0 + 1, release(digital("X", &[1])));
    s.add(&r);
    let junk = b"not a keep list".to_vec();
    let h = blob_hash(&junk);
    s.add(&revoke(&a, T0 + 2, Some(vec![]), Some(h)));
    assert_eq!(status(&s, &r), Pending(PendingReason::WaitingForKeepList(h)));
    s.put(&junk).unwrap();
    assert_eq!(status(&s, &r), Revoked);
}

#[test]
fn revoked_entry_kept_by_one_revoke_while_another_blob_is_missing() {
    let s = TestStore::new();
    let a = ident(12);
    s.add(&a.device_entry(T0));
    let r = a.sign(T0 + 1, release(digital("X", &[1])));
    s.add(&r);
    s.add(&revoke(&a, T0 + 2, None, Some(BlobHash([9; 32]))));
    assert_eq!(status(&s, &r), Pending(PendingReason::WaitingForKeepList(BlobHash([9; 32]))));
    s.add(&revoke(&a, T0 + 3, Some(vec![id_of(&r)]), None));
    assert_eq!(status(&s, &r), Valid);
}

#[test]
fn entries_from_the_future() {
    let s = TestStore::new();
    let a = ident(13);
    s.add(&a.device_entry(T0));
    let now = s.now();
    let edge = a.sign(now + CLOCK_SLACK_MS, release(digital("Edge", &[1])));
    s.add(&edge);
    assert_eq!(status(&s, &edge), Valid);
    let ahead = a.sign(now + CLOCK_SLACK_MS + 1, release(digital("Ahead", &[2])));
    assert_eq!(s.insert(&ahead).unwrap(), InsertOutcome::Pending(PendingReason::FromTheFuture));
    assert!(!synced(&s, &a).contains(&id_of(&ahead)));
    assert!(s.search("ahead", 5).unwrap().is_empty());
    // The clock moves on: the next view promotes it.
    s.set_now(now + 1);
    assert!(s.search("ahead", 5).unwrap().len() == 1);
    assert_eq!(status(&s, &ahead), Valid);
    assert!(synced(&s, &a).contains(&id_of(&ahead)));
    // A device entry from the future keeps its device's entries pending until it is due.
    let b = ident(14);
    let far = s.now() + 3_600_000;
    let d = b.device_entry(far);
    let r = b.sign(T0, release(digital("Waits", &[3])));
    s.insert(&r).unwrap();
    assert_eq!(s.insert(&d).unwrap(), InsertOutcome::Pending(PendingReason::FromTheFuture));
    assert_eq!(status(&s, &r), Pending(PendingReason::UnknownDevice));
    s.set_now(far);
    s.refresh().unwrap();
    assert_eq!(status(&s, &d), Valid);
    assert_eq!(status(&s, &r), Valid);
}

#[test]
fn retracts() {
    let s = TestStore::new();
    let a = user();
    let b = key3();
    s.add(&a.device_entry(T0));
    s.add(&b.device_entry(T0));
    // A retract that arrives before its target: valid now, hides the target when it comes.
    let r = a.sign(T0 + 1, release(digital("Gone", &[1])));
    let x = retract(&a, T0 + 2, &r);
    s.add(&x);
    s.add(&r);
    assert_eq!(status(&s, &r), Valid);
    assert!(s.is_retracted(&id_of(&r)).unwrap());
    assert!(!s.is_visible(&id_of(&r)).unwrap());
    assert!(s.search("gone", 5).unwrap().is_empty());
    assert!(synced(&s, &a).contains(&id_of(&r)), "retracted entries stay in the sync set");
    // A retract of another author's entry, arriving first: invalid once the target is known; the target shows.
    let theirs = b.sign(T0 + 3, release(digital("Theirs", &[2])));
    let bad = retract(&a, T0 + 4, &theirs);
    s.add(&bad);
    assert_eq!(status(&s, &bad), Valid);
    s.add(&theirs);
    assert_eq!(status(&s, &bad), Invalid);
    assert_eq!(s.state(&id_of(&bad)).unwrap(), EntryState::Invalid);
    assert!(s.entry(&id_of(&bad)).unwrap().is_none(), "an invalid entry's bytes go");
    assert!(s.is_visible(&id_of(&theirs)).unwrap());
    // Retracts of key entries and of retracts are invalid.
    let of_device = retract(&a, T0 + 5, &a.device_entry(T0));
    assert!(matches!(s.insert(&of_device).unwrap(), InsertOutcome::Invalid(_)));
    let of_retract = retract(&a, T0 + 6, &x);
    assert!(matches!(s.insert(&of_retract).unwrap(), InsertOutcome::Invalid(_)));
    assert!(s.is_retracted(&id_of(&r)).unwrap());
    // A retracted trust no longer counts.
    s.set_identity(&a.key()).unwrap();
    let t = a.sign(T0 + 7, EntryBody::Trust(Trust { key: b.key(), note: None }));
    s.add(&t);
    assert_eq!(s.active_registers(&a.key(), false).unwrap(), [b.key()]);
    s.add(&retract(&a, T0 + 8, &t));
    assert!(s.active_registers(&a.key(), false).unwrap().is_empty());
    assert!(!s.trust_sets().unwrap().trusted.contains(&b.key()));
}

#[test]
fn supersede() {
    let s = TestStore::new();
    let a = ident(15);
    let b = ident(16);
    s.add(&a.device_entry(T0));
    s.add(&b.device_entry(T0));
    let old = a.sign(T0 + 1, release(digital("Old", &[1])));
    s.add(&old);
    // The superseder arrives while its device is unknown: not honoured until valid.
    let c = ident(17);
    let c_old = c.sign(T0 + 1, release(digital("C old", &[5])));
    let c_new = c.sign(T0 + 2, superseding("C new", &[5], &c_old));
    s.insert(&c_new).unwrap();
    s.insert(&c_old).unwrap();
    s.add(&c.device_entry(T0));
    assert!(!s.is_visible(&id_of(&c_old)).unwrap());
    assert!(s.is_visible(&id_of(&c_new)).unwrap());

    let new1 = a.sign(T0 + 2, superseding("New one", &[1], &old));
    s.add(&new1);
    assert!(!s.is_visible(&id_of(&old)).unwrap());
    assert_eq!(s.superseded_by(&id_of(&old)).unwrap(), [id_of(&new1)]);
    // Two superseders not themselves superseded: both shown.
    let new2 = a.sign(T0 + 3, superseding("New two", &[1], &old));
    s.add(&new2);
    assert!(s.is_visible(&id_of(&new1)).unwrap() && s.is_visible(&id_of(&new2)).unwrap());
    let hits = s.search("new", 10).unwrap();
    assert_eq!(hits.iter().filter(|h| h.author == a.key()).count(), 2);
    // Retracting both brings the old record back.
    s.add(&retract(&a, T0 + 4, &new1));
    assert!(!s.is_visible(&id_of(&old)).unwrap());
    s.add(&retract(&a, T0 + 5, &new2));
    assert!(s.is_visible(&id_of(&old)).unwrap());
    assert!(s.superseded_by(&id_of(&old)).unwrap().is_empty());
    // `supersedes` naming another author's release, or a non-release, is ignored and the record stays valid.
    let other = b.sign(T0 + 6, superseding("Other", &[2], &old));
    s.add(&other);
    assert_eq!(status(&s, &other), Valid);
    assert!(s.is_visible(&id_of(&old)).unwrap() && s.is_visible(&id_of(&other)).unwrap());
    let prof = a.sign(T0 + 7, EntryBody::Profile(Profile { name: "A".into(), about: None, avatar: None }));
    s.add(&prof);
    let odd = a.sign(T0 + 8, superseding("Odd", &[3], &prof));
    s.add(&odd);
    assert!(s.is_visible(&id_of(&odd)).unwrap());
    // A chain: a superseded superseder still hides what it supersedes (it is valid and not retracted).
    let v3 = a.sign(T0 + 9, superseding("Third", &[1], &odd));
    s.add(&v3);
    let v4 = a.sign(T0 + 10, superseding("Fourth", &[1], &v3));
    s.add(&v4);
    assert!(!s.is_visible(&id_of(&odd)).unwrap());
    assert!(!s.is_visible(&id_of(&v3)).unwrap());
    assert!(s.is_visible(&id_of(&v4)).unwrap());
}

#[test]
fn uninterpreted_entries() {
    let s = TestStore::new();
    let a = ident(18);
    s.add(&a.device_entry(T0));
    let unknown_type = raw(&a.device, &a.key(), T0 + 1, 1, "zzz");
    let other_v = raw(&a.device, &a.key(), T0 + 2, 2, "release");
    assert_eq!(s.insert(&unknown_type).unwrap(), InsertOutcome::Stored);
    assert_eq!(s.insert(&other_v).unwrap(), InsertOutcome::Stored);
    assert_eq!(status(&s, &unknown_type), Uninterpreted);
    assert_eq!(status(&s, &other_v), Uninterpreted);
    assert_eq!(synced(&s, &a).len(), 3);
    assert_eq!(EntryStore::get(&*s, &id_of(&other_v)).unwrap().as_ref(), Some(&other_v));
    // An unknown type signed by the root is invalid (rule 3: only `device` and `revoke` are root-signed).
    let by_root = raw(&a.root, &a.key(), T0 + 3, 1, "zzz");
    assert!(matches!(s.insert(&by_root).unwrap(), InsertOutcome::Invalid(_)));
    // A known type whose body does not fit is invalid.
    let bad_body = raw(&a.device, &a.key(), T0 + 4, 1, "trust");
    assert!(matches!(s.insert(&bad_body).unwrap(), InsertOutcome::Invalid(_)));
    assert_eq!(s.state(&id_of(&bad_body)).unwrap(), EntryState::Invalid);
    assert_eq!(s.insert(&bad_body).unwrap(), InsertOutcome::Known);
}

#[test]
fn refusals() {
    let s = TestStore::new();
    let a = ident(19);
    let d = a.device_entry(T0);
    let r = a.sign(T0 + 1, release(digital("Spam", &[1])));
    assert_eq!(s.refuse(&d, "blocked").unwrap(), InsertOutcome::Invalid("blocked".into()));
    assert_eq!(s.refuse(&r, "blocked").unwrap(), InsertOutcome::Invalid("blocked".into()));
    for e in [&d, &r] {
        assert_eq!(s.state(&id_of(e)).unwrap(), EntryState::Invalid);
        assert_eq!(s.insert(e).unwrap(), InsertOutcome::Known);
        assert_eq!(status(&s, e), Refused);
    }
    // The checks still run before a refusal is recorded (on a new ID: a known ID is `Known` before any check).
    let mut bad = a.sign(T0 + 2, release(digital("Spam 2", &[2])));
    bad.sig.0[0] ^= 1;
    assert_eq!(s.refuse(&bad, "blocked").unwrap(), InsertOutcome::Rejected(RejectReason::Signature));
    assert_eq!(s.forget_refused(&a.key()).unwrap(), 2);
    assert_eq!(s.state(&id_of(&r)).unwrap(), EntryState::Unknown);
    s.add(&d);
    s.add(&r);
    assert!(s.is_visible(&id_of(&r)).unwrap());
}

#[test]
fn reopen_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("szn.sqlite");
    let a = ident(20);
    let r = a.sign(T0 + 1, release(digital("Persist", &[1])));
    let open = || szn_store::Store::open_with_clock(&path, Box::new(|| T0 + 3_600_000)).unwrap();
    {
        let s = open();
        s.insert(&a.device_entry(T0)).unwrap();
        s.insert(&r).unwrap();
        s.put(b"blob").unwrap();
        s.set_identity(&a.key()).unwrap();
    }
    let s = open();
    assert_eq!(s.entry_info(&id_of(&r)).unwrap().unwrap().status, Valid);
    assert_eq!(s.identity().unwrap(), Some(a.key()));
    assert_eq!(BlobStore::get(&s, &blob_hash(b"blob")).unwrap().as_deref(), Some(&b"blob"[..]));
    assert_eq!(s.search("persist", 5).unwrap().len(), 1);
}
