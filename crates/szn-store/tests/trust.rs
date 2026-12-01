//! SPEC §6 trust sets and quotas, on entries signed with the entries.json test keys (the user = test key 1 with
//! device test key 2; test key 3) and other test identities.

mod common;

use common::*;
use szn_model::conformance::{T0, TestIdentity, id_of};
use szn_model::*;
use szn_store::trust::{FOLLOWED_QUOTA, TRUSTED_QUOTA};
use szn_store::{AuthorClass, Quota, QuotaUse};

fn trust(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Trust(Trust { key: key.key(), note: None }))
}

fn untrust(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Untrust(KeyTarget { key: key.key() }))
}

fn block(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Block(Block { key: key.key(), reason: None }))
}

fn unblock(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Unblock(KeyTarget { key: key.key() }))
}

fn setup(s: &TestStore, ids: &[&TestIdentity]) {
    for i in ids {
        s.add(&i.device_entry(T0));
    }
}

#[test]
fn followed_in_priority_order() {
    let s = TestStore::new();
    let me = user();
    let (f1, f2, f3) = (key3(), ident(30), ident(31));
    s.set_identity(&me.key()).unwrap();
    s.follow(&f1.key()).unwrap();
    s.follow(&f2.key()).unwrap();
    s.follow(&f1.key()).unwrap();
    assert_eq!(s.follows().unwrap(), [f1.key(), f2.key()]);
    let t = s.trust_sets().unwrap();
    assert_eq!(t.followed, [me.key(), f1.key(), f2.key()]);
    assert_eq!(t.priority(&me.key()), Some(0));
    assert_eq!(t.priority(&f2.key()), Some(2));
    s.set_follows(&[f3.key(), f2.key(), f1.key(), f3.key()]).unwrap();
    assert_eq!(s.trust_sets().unwrap().followed, [me.key(), f3.key(), f2.key(), f1.key()]);
    s.unfollow(&f2.key()).unwrap();
    assert_eq!(s.follows().unwrap(), [f3.key(), f1.key()]);
    // Following one's own key changes nothing: the user is always first.
    s.follow(&me.key()).unwrap();
    assert_eq!(s.trust_sets().unwrap().followed, [me.key(), f3.key(), f1.key()]);
    let t = s.trust_sets().unwrap();
    assert_eq!(t.class(&me.key()), AuthorClass::Own);
    assert_eq!(t.class(&f1.key()), AuthorClass::Followed);
    assert_eq!(t.class(&f2.key()), AuthorClass::Unknown);
    assert!(t.is_trusted(&me.key()) && t.is_trusted(&f1.key()) && !t.is_trusted(&f2.key()));
}

#[test]
fn trust_sets() {
    let s = TestStore::new();
    let me = user();
    let f1 = key3();
    let f2 = ident(30);
    let (t1, t2, x, y, z) = (ident(31), ident(32), ident(33), ident(34), ident(35));
    let stranger = ident(36);
    setup(&s, &[&me, &f1, &f2, &t1, &t2, &x, &y, &z, &stranger]);
    s.set_identity(&me.key()).unwrap();
    s.set_follows(&[f1.key(), f2.key()]).unwrap();

    // One level: f1 trusts t1, t1 trusts t2; only t1 is trusted.
    s.add(&trust(&f1, T0 + 1, &t1));
    s.add(&trust(&t1, T0 + 1, &t2));
    // Block beats trust: f1 trusts x, f2 blocks x.
    s.add(&trust(&f1, T0 + 2, &x));
    s.add(&block(&f2, T0 + 2, &x));
    // The user's own trust and block apply.
    s.add(&trust(&me, T0 + 3, &y));
    s.add(&block(&me, T0 + 3, &z));
    // Own follows beat blocks: f1 blocks f2, whom the user follows.
    s.add(&block(&f1, T0 + 4, &f2));
    // Entries by keys that are not followed do nothing: a stranger blocks t1; a trusted key blocks y.
    s.add(&block(&stranger, T0 + 5, &t1));
    s.add(&block(&t1, T0 + 5, &y));

    let t = s.trust_sets().unwrap();
    let set = |v: &[&TestIdentity]| v.iter().map(|i| i.key()).collect::<std::collections::HashSet<_>>();
    assert_eq!(t.trusted, set(&[&me, &f1, &f2, &t1, &y]));
    assert_eq!(t.blocked, set(&[&x, &z]));
    assert_eq!(t.class(&t1.key()), AuthorClass::Trusted);
    assert_eq!(t.class(&t2.key()), AuthorClass::Unknown);
    assert_eq!(t.class(&x.key()), AuthorClass::Blocked);
    assert_eq!(t.class(&f2.key()), AuthorClass::Followed);
    assert_eq!(t.trusted_by[&t1.key()], [f1.key()]);
    assert_eq!(t.blocked_by[&x.key()], [f2.key()]);
    assert_eq!(t.blocked_by[&z.key()], [me.key()]);
    assert!(!t.trusted_by.contains_key(&x.key()));

    // Untrust and unblock: per key, the latest (ts, entry_id) entry counts.
    s.add(&unblock(&f2, T0 + 10, &x));
    assert!(s.trust_sets().unwrap().trusted.contains(&x.key()));
    s.add(&untrust(&f1, T0 + 11, &x));
    assert_eq!(s.trust_sets().unwrap().class(&x.key()), AuthorClass::Unknown);
    // An older trust does not undo a newer untrust.
    s.add(&trust(&f1, T0 + 9, &x));
    assert_eq!(s.trust_sets().unwrap().class(&x.key()), AuthorClass::Unknown);
    s.add(&trust(&f1, T0 + 12, &x));
    assert_eq!(s.trust_sets().unwrap().class(&x.key()), AuthorClass::Trusted);
    // Entries with the same ts: the higher entry ID wins.
    let (a, b) = (block(&f2, T0 + 20, &t1), unblock(&f2, T0 + 20, &t1));
    s.add(&a);
    s.add(&b);
    let blocked = s.trust_sets().unwrap().blocked.contains(&t1.key());
    assert_eq!(blocked, id_of(&a) > id_of(&b));

    // Unfollowing f2 drops its blocks and makes it a plain trusted-by-nobody key; f1's block on f2 now applies.
    s.unfollow(&f2.key()).unwrap();
    let t = s.trust_sets().unwrap();
    assert_eq!(t.class(&f2.key()), AuthorClass::Blocked);
    assert_eq!(t.class(&t1.key()), AuthorClass::Trusted);
    // Following t2 brings in nothing t1 said (one level), but t2's own entries now count.
    s.follow(&t2.key()).unwrap();
    s.add(&trust(&t2, T0 + 30, &stranger));
    assert_eq!(s.trust_sets().unwrap().class(&stranger.key()), AuthorClass::Trusted);
}

#[test]
fn trust_without_identity_or_follows() {
    let s = TestStore::new();
    let a = ident(40);
    let b = ident(41);
    setup(&s, &[&a, &b]);
    s.add(&trust(&a, T0 + 1, &b));
    let t = s.trust_sets().unwrap();
    assert!(t.followed.is_empty() && t.trusted.is_empty() && t.blocked.is_empty());
    assert_eq!(t.class(&b.key()), AuthorClass::Unknown);
    assert!(s.replicated().unwrap().is_empty());
}

#[test]
fn quotas() {
    let s = TestStore::new();
    let me = user();
    let f = key3();
    let t = ident(42);
    let busy = ident(43);
    setup(&s, &[&me, &f, &t, &busy]);
    s.set_identity(&me.key()).unwrap();
    s.follow(&f.key()).unwrap();
    s.add(&trust(&f, T0 + 1, &t));
    s.add(&trust(&f, T0 + 1, &busy));
    // A release by `t` with a 5-byte log stored: counted in its blob bytes.
    let log = s.put(b"a log").unwrap();
    let r = szn_model::conformance::test_release("Logged", &pcm(&[1]), Some(&[0]), &[(FileRole::Log, log, 5)]);
    s.add(&t.sign(T0 + 2, release(r)));

    let reps = s.replicated().unwrap();
    let order: Vec<PublicKey> = reps.iter().map(|q| q.author).collect();
    let mut others = vec![t.key(), busy.key()];
    others.sort();
    assert_eq!(order, [vec![me.key(), f.key()], others].concat());
    let of = |k: PublicKey| s.replicated().unwrap().into_iter().find(|q| q.author == k).unwrap();
    assert_eq!(of(me.key()).quota, None);
    assert_eq!(of(f.key()).quota, Some(FOLLOWED_QUOTA));
    assert_eq!(of(f.key()).entries, 3, "device and two trusts");
    let qt = of(t.key());
    assert_eq!(
        (qt.class, qt.quota, qt.entries, qt.blob_bytes, qt.busiest_day),
        (AuthorClass::Trusted, Some(TRUSTED_QUOTA), 2, 5, 2)
    );

    // A trusted key with 2,000 entries on one UTC day reaches its quota: no longer synced, entries kept.
    let day = T0 - T0 % 86_400_000;
    let many: Vec<SignedEntry> = (0..1999u64)
        .map(|n| busy.sign(day + n, EntryBody::Profile(Profile { name: format!("n{n}"), about: None, avatar: None })))
        .collect();
    for o in s.insert_all(&many).unwrap() {
        assert_eq!(o, szn_model::store::InsertOutcome::Stored);
    }
    let qb = of(busy.key());
    assert_eq!((qb.entries, qb.busiest_day), (2000, 2000));
    assert!(qb.full());
    assert!(!s.sync_authors().unwrap().contains(&busy.key()));
    assert!(s.sync_authors().unwrap().contains(&t.key()));
    assert_eq!(s.sync_items(&[busy.key()]).unwrap().len(), 2000);
    // Followed, the same author is under its quota again.
    s.follow(&busy.key()).unwrap();
    assert!(!of(busy.key()).full());
    assert!(s.sync_authors().unwrap().contains(&busy.key()));

    // The limits, each on its own.
    let q = |entries, blob_bytes, busiest_day, quota| QuotaUse {
        author: me.key(),
        class: AuthorClass::Trusted,
        entries,
        blob_bytes,
        busiest_day,
        quota,
    };
    let lim = Quota { entries: 10, blob_bytes: 100, per_day: 5 };
    assert!(!q(9, 99, 4, Some(lim)).full());
    assert!(q(10, 0, 0, Some(lim)).full());
    assert!(q(0, 100, 0, Some(lim)).full());
    assert!(q(0, 0, 5, Some(lim)).full());
    assert!(!q(u64::MAX, u64::MAX, u64::MAX, None).full());
    assert_eq!(TRUSTED_QUOTA, Quota { entries: 20_000, blob_bytes: 100_000_000, per_day: 2_000 });
    assert_eq!(FOLLOWED_QUOTA, Quota { entries: 200_000, blob_bytes: 1_000_000_000, per_day: 20_000 });
}
