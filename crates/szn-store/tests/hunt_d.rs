//! Bug hunt, part D (the store and the data model). Each test failed on dev a0ed1ff.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::*;
use szn_model::cbor::{self, Value};
use szn_model::conformance::{T0, TestIdentity, id_of};
use szn_model::keys::SecretKey;
use szn_model::store::*;
use szn_model::*;
use szn_store::{GroupScope, GroupState, PrivateGroup, Status, Store};

struct Group {
    store: Arc<Store>,
    _clock: Arc<AtomicU64>,
    scope: GroupScope,
    id: GroupId,
    founder: TestIdentity,
    _dir: tempfile::TempDir,
}

fn put(scope: &GroupScope, e: &SignedEntry) -> EntryId {
    assert_eq!(scope.insert(e).unwrap(), InsertOutcome::Stored, "{:?}", decode_entry(&e.entry_bytes));
    id_of(e)
}

/// A store whose node founded a group (identity 10), as `szn group create` leaves it.
fn group() -> Group {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(T0 + 3_600_000));
    let c = clock.clone();
    let store = Arc::new(
        Store::open_with_clock(&dir.path().join("szn.sqlite"), Box::new(move || c.load(Ordering::SeqCst))).unwrap(),
    );
    let founder = ident(10);
    store.set_identity(&founder.key()).unwrap();
    let charter = founder.sign(T0 + 10, EntryBody::Group(Charter { name: "Fridays".into(), nonce: [7; 16] }));
    let id = GroupId(id_of(&charter).0);
    let scope = GroupScope::new(store.clone(), id);
    put(&scope, &founder.device_entry(T0));
    put(&scope, &charter);
    store
        .add_private_group(&PrivateGroup {
            id,
            name: "Fridays".into(),
            founder: founder.key(),
            identity: founder.key(),
            state: GroupState::Joined,
            folder: None,
            joined: T0 + 10,
            invite: None,
            error: None,
            created: None,
        })
        .unwrap();
    Group { store, _clock: clock, scope, id, founder, _dir: dir }
}

/// DATA-1: SPEC §13 validity 6: "Entries of a removed member stay stored, and count again if the identity is admitted
/// again." The 10-minute prune (`drop_unreplicated`) counted only current members as replicated, so it deleted them.
#[test]
fn removed_members_group_entries_stay_stored() {
    let g = group();
    let a = ident(11);
    put(&g.scope, &a.device_entry(T0));
    put(&g.scope, &g.founder.sign_in(T0 + 20, EntryBody::Member(Member { key: a.key(), name: None }), Some(&g.id)));
    let rel = a.sign_in(T0 + 30, release(digital("Shared", &[1])), Some(&g.id));
    put(&g.scope, &rel);
    g.store.drop_unreplicated().unwrap();
    assert_eq!(g.store.state(&id_of(&rel)).unwrap(), EntryState::Held, "a member's entries stay");

    put(&g.scope, &g.founder.sign_in(T0 + 40, EntryBody::Unmember(KeyTarget { key: a.key() }), Some(&g.id)));
    // The daemon's prune thread, ten minutes later.
    let left = g.store.drop_unreplicated().unwrap();
    // Admitted again.
    put(&g.scope, &g.founder.sign_in(T0 + 50, EntryBody::Member(Member { key: a.key(), name: None }), Some(&g.id)));
    assert_eq!(
        (g.store.state(&id_of(&rel)).unwrap(), g.store.group_record_count(&g.id).unwrap()),
        (EntryState::Held, 1),
        "the removed member's release was dropped: {left:?}"
    );
}

/// DATA-1 with the leaving rule (SPEC §6): a removed member's group entries stay, but its public feed goes once the
/// user stops replicating it, as anyone's. DATA-1's fix counted every key a founder ever certified as replicated, so
/// a removed member the user had followed kept its whole public feed after an unfollow (the desktop apptest's
/// `unfollow_clean` after `groups_remove`).
#[test]
fn removed_members_public_feed_goes_when_unfollowed() {
    let g = group();
    let a = ident(11);
    g.store.follow(&a.key()).unwrap();
    let device = a.device_entry(T0);
    put(&g.scope, &device);
    let public = a.sign(T0 + 15, release(digital("Public", &[2])));
    assert_eq!(g.store.insert(&public).unwrap(), InsertOutcome::Stored);
    put(&g.scope, &g.founder.sign_in(T0 + 20, EntryBody::Member(Member { key: a.key(), name: None }), Some(&g.id)));
    let rel = a.sign_in(T0 + 30, release(digital("Shared", &[1])), Some(&g.id));
    put(&g.scope, &rel);
    put(&g.scope, &g.founder.sign_in(T0 + 40, EntryBody::Unmember(KeyTarget { key: a.key() }), Some(&g.id)));
    assert_eq!(g.store.drop_unreplicated().unwrap(), szn_store::Left::default(), "followed: everything stays");

    g.store.unfollow(&a.key()).unwrap();
    let left = g.store.drop_unreplicated().unwrap();
    let states = |g: &Group| [&public, &rel, &device].map(|e| g.store.state(&id_of(e)).unwrap());
    assert_eq!(
        states(&g),
        [EntryState::Unknown, EntryState::Held, EntryState::Held],
        "unfollowed: the public release goes, the group release and the key that signs it stay: {left:?}"
    );
    assert_eq!(left, szn_store::Left { authors: 1, entries: 1, ..Default::default() });
    assert_eq!(g.store.drop_unreplicated().unwrap(), szn_store::Left::default(), "left once");

    // Admitted again: the group release counts again.
    put(&g.scope, &g.founder.sign_in(T0 + 50, EntryBody::Member(Member { key: a.key(), name: None }), Some(&g.id)));
    assert_eq!(g.store.group_record_count(&g.id).unwrap(), 1);
}

/// An entry whose body does not decode (a `release` with a body of one unknown field), signed by `signer`.
fn bad_body(signer: &SecretKey, author: &PublicKey, ts: u64) -> SignedEntry {
    let m = Value::Map(vec![
        ("v".into(), Value::Uint(1)),
        ("author".into(), Value::Bytes(author.0.to_vec())),
        ("signer".into(), Value::Bytes(signer.public().0.to_vec())),
        ("ts".into(), Value::Uint(ts)),
        ("type".into(), Value::Text("release".into())),
        ("body".into(), Value::Map(vec![("x".into(), Value::Uint(1))])),
    ]);
    signer.sign_entry_bytes(cbor::encode(&m))
}

/// DATA-34: SPEC §5 rule 7: a retract of another author's entry is invalid. Stored after its target it was; stored
/// before a target whose body is invalid, it stayed valid: `insert_in` returned early on a body error and never
/// re-checked the retracts that wait for that ID. The result depended on arrival order, so nodes disagreed.
#[test]
fn retract_of_invalid_target_depends_on_order() {
    let (a, b) = (user(), key3());
    let target = bad_body(&b.device, &b.key(), T0 + 1);
    let x = a.sign(T0 + 2, EntryBody::Retract(Retract { entry: id_of(&target) }));
    let status = |first: &SignedEntry, second: &SignedEntry| {
        let s = TestStore::new();
        s.add(&a.device_entry(T0));
        s.add(&b.device_entry(T0));
        s.insert(first).unwrap();
        s.insert(second).unwrap();
        s.entry_info(&id_of(&x)).unwrap().unwrap().status
    };
    let target_first = status(&target, &x);
    let retract_first = status(&x, &target);
    assert_eq!(target_first, Status::Invalid);
    assert_eq!(retract_first, target_first, "the retract's status depends on arrival order");
}

/// DATA-20: the key-state cache is rebuilt inside a transaction from rows not yet committed. When the commit fails,
/// the rows go but the cache kept them: a device entry rolled back still made later entries of its device valid.
#[test]
fn a_failed_commit_leaves_no_device_key_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("szn.sqlite");
    let store = Store::open_with_clock(&path, Box::new(|| T0 + 3_600_000)).unwrap();
    let a = ident(12);
    let unknown = InsertOutcome::Pending(PendingReason::UnknownDevice);
    // Signed by a device the store has no entry for yet: it waits for one.
    let first = a.sign(T0 + 20, release(digital("One", &[1])));
    assert_eq!(store.insert(&first).unwrap(), unknown);
    // The device entry arrives, and its commit fails: a deferred foreign key that a trigger breaks is checked only at
    // commit, which then fails and rolls the transaction back.
    let other = rusqlite::Connection::open(&path).unwrap();
    other
        .execute_batch(
            "CREATE TABLE hunt_parent (id INTEGER PRIMARY KEY);
             CREATE TABLE hunt_child (p INTEGER REFERENCES hunt_parent (id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER hunt_fail AFTER INSERT ON entries BEGIN INSERT INTO hunt_child VALUES (1); END;",
        )
        .unwrap();
    assert!(store.insert(&a.device_entry(T0)).is_err(), "the commit was meant to fail");
    other.execute_batch("DROP TRIGGER hunt_fail").unwrap();
    assert_eq!(
        store.entry_info(&id_of(&first)).unwrap().unwrap().status,
        Status::Pending(PendingReason::UnknownDevice)
    );
    // The device entry is not stored, so another entry of that device waits too.
    let second = a.sign(T0 + 30, release(digital("Two", &[2])));
    assert_eq!(store.insert(&second).unwrap(), unknown, "the rolled-back device entry still counts");
}

/// DATA-3: the cache prune deleted an evicted entry's small blobs as soon as no `small_blobs` row named them, but
/// only valid entries have such rows: a log that a waiting release of the node's own identity also names went with
/// the cached release, and that release lacked it once valid.
#[test]
fn evicting_a_cached_release_keeps_a_log_a_waiting_release_names() {
    let s = TestStore::new();
    let me = ident(13);
    s.set_identity(&me.key()).unwrap();
    let other = ident(14);
    let log = b"Exact Audio Copy extraction logfile\n".to_vec();
    let hash = s.put(&log).unwrap();
    let files = [(FileRole::Log, hash, log.len() as u64)];
    // A cached release (its author is not replicated) and one of the node's own that waits for its device entry.
    s.add(&other.device_entry(T0));
    s.add(&other.sign(T0 + 20, release(szn_model::conformance::test_release("Old", &pcm(&[1]), None, &files))));
    let mine = me.sign(T0 + 30, release(szn_model::conformance::test_release("New", &pcm(&[2]), None, &files)));
    assert_eq!(s.insert(&mine).unwrap(), InsertOutcome::Pending(PendingReason::UnknownDevice));
    s.set_cache_limit(0).unwrap();
    let p = s.prune_cache().unwrap();
    assert!(p.entries >= 1, "the cached release goes: {p:?}");
    s.add(&me.device_entry(T0));
    assert_eq!(s.state(&id_of(&mine)).unwrap(), EntryState::Held);
    assert_eq!(s.size(&hash).unwrap(), Some(log.len() as u64), "the log the node's own release names was deleted");
}
