//! Bug hunt, part D (the store and the data model): confirming tests, each ignored with its finding's ID.
//! Run with `cargo test -p szn-store --test hunt_d -- --ignored`.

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

/// SPEC §13 validity 6: "Entries of a removed member stay stored, and count again if the identity is admitted again."
/// The 10-minute prune (`drop_unreplicated`) counts only current members as replicated, so it deletes them.
#[test]
#[ignore = "hunt: DATA-1"]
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

/// SPEC §5 rule 7: a retract of another author's entry is invalid. Stored after its target it is; stored before a
/// target whose body is invalid, it stays valid: `insert_in` returns early on a body error and never re-checks the
/// retracts that wait for that ID. The result depends on arrival order, so nodes disagree.
#[test]
#[ignore = "hunt: DATA-34"]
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
