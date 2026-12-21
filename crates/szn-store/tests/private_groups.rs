//! Private groups in the store (SPEC §13): group entries stay out of everything public, a group's scope takes and
//! serves only that group's entries by its members, membership follows the founder's certificates and revocations,
//! retracts and supersedes stay within their group, invites work once.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::*;
use szn_model::conformance::{T0, TestIdentity, id_of};
use szn_model::invite::{INVITE_LIFETIME_MS, Invite};
use szn_model::store::*;
use szn_model::*;
use szn_store::{GroupScope, GroupState, InviteRefusal, InviteState, MemberOf, PrivateGroup, Status, Store};

struct Fixture {
    store: Arc<Store>,
    clock: Arc<AtomicU64>,
    scope: GroupScope,
    id: GroupId,
    founder: TestIdentity,
    charter: SignedEntry,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn set_now(&self, ms: u64) {
        self.clock.store(ms, Ordering::SeqCst);
    }

    fn status(&self, e: &SignedEntry) -> Status {
        self.store.entry_info(&id_of(e)).unwrap().unwrap().status
    }

    fn members(&self) -> Vec<PublicKey> {
        self.store.group_member_keys(&self.id).unwrap()
    }
}

fn charter(founder: &TestIdentity, name: &str) -> SignedEntry {
    founder.sign(T0 + 10, EntryBody::Group(Charter { name: name.into(), nonce: [7; 16] }))
}

fn member(founder: &TestIdentity, g: &GroupId, ts: u64, who: &TestIdentity, name: &str) -> SignedEntry {
    founder.sign_in(ts, EntryBody::Member(Member { key: who.key(), name: Some(name.into()) }), Some(g))
}

fn unmember(founder: &TestIdentity, g: &GroupId, ts: u64, who: &TestIdentity) -> SignedEntry {
    founder.sign_in(ts, EntryBody::Unmember(KeyTarget { key: who.key() }), Some(g))
}

fn peer(who: &TestIdentity, g: &GroupId, ts: u64, peer: u8, name: &str) -> SignedEntry {
    let body =
        EntryBody::Peer(PeerNode { peer: vec![peer; 38], addrs: vec![vec![4, 127, 0, 0, 1]], name: Some(name.into()) });
    who.sign_in(ts, body, Some(g))
}

fn put(scope: &GroupScope, e: &SignedEntry) -> EntryId {
    assert_eq!(scope.insert(e).unwrap(), InsertOutcome::Stored, "{:?}", decode_entry(&e.entry_bytes));
    id_of(e)
}

fn synced(s: &dyn EntryStore, who: &[&TestIdentity]) -> Vec<EntryId> {
    let keys: Vec<PublicKey> = who.iter().map(|w| w.key()).collect();
    s.sync_items(&keys).unwrap().into_iter().map(|i| i.id).collect()
}

/// A store holding a group founded by identity 10: its charter and the founder's device entry.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(T0 + 3_600_000));
    let c = clock.clone();
    let store = Arc::new(
        Store::open_with_clock(&dir.path().join("szn.sqlite"), Box::new(move || c.load(Ordering::SeqCst))).unwrap(),
    );
    let founder = ident(10);
    let charter = charter(&founder, "Friday listening");
    let id = GroupId(id_of(&charter).0);
    let scope = GroupScope::new(store.clone(), id);
    put(&scope, &founder.device_entry(T0));
    put(&scope, &charter);
    Fixture { store, clock, scope, id, founder, charter, _dir: dir }
}

#[test]
fn group_entries_never_go_public() {
    let f = fixture();
    let m = ident(11);
    let cert = member(&f.founder, &f.id, T0 + 20, &m, "Sam");
    let rel = m.sign_in(T0 + 30, release(cd("Group only", &[1, 2], &[0, 20000])), Some(&f.id));
    let public = m.sign(T0 + 31, release(digital("Public", &[3])));
    // The public side of the store takes none of them, and leaves no trace.
    for e in [&f.charter, &cert, &rel] {
        if f.store.entry_info(&id_of(e)).unwrap().is_none() {
            assert_eq!(f.store.insert(e).unwrap(), InsertOutcome::Rejected(RejectReason::Scope));
            assert_eq!(f.store.state(&id_of(e)).unwrap(), EntryState::Unknown);
        }
    }
    // A member entry without its group field is a group entry too, and fits no scope.
    let bare = f.founder.sign(T0 + 21, EntryBody::Member(Member { key: m.key(), name: None }));
    assert_eq!(f.store.insert(&bare).unwrap(), InsertOutcome::Rejected(RejectReason::Scope));
    assert_eq!(f.scope.insert(&bare).unwrap(), InsertOutcome::Rejected(RejectReason::Scope));
    // The group's scope takes the group's entries and device entries, not public ones.
    put(&f.scope, &m.device_entry(T0));
    put(&f.scope, &cert);
    put(&f.scope, &rel);
    assert_eq!(f.scope.insert(&public).unwrap(), InsertOutcome::Rejected(RejectReason::Scope));
    f.store.insert(&public).unwrap();
    // Another group's scope takes none of this group's entries.
    let other = GroupScope::new(f.store.clone(), GroupId([9; 32]));
    let rel2 = m.sign_in(T0 + 32, release(digital("Elsewhere", &[4])), Some(&f.id));
    assert_eq!(other.insert(&rel2).unwrap(), InsertOutcome::Rejected(RejectReason::Scope));

    // Sync sets, bundles and finds.
    let public_set = synced(&*f.store, &[&f.founder, &m]);
    assert_eq!(public_set.len(), 3, "two device entries and the public release");
    assert!(!public_set.contains(&id_of(&rel)) && !public_set.contains(&id_of(&f.charter)));
    let group_set = synced(&f.scope, &[&f.founder, &m]);
    assert_eq!(group_set.len(), 3, "charter, certificate, release");
    assert!(group_set.contains(&id_of(&rel)) && group_set.contains(&id_of(&f.charter)));
    assert!(f.store.bundle(&[id_of(&rel)]).unwrap().entries.is_empty());
    let b = f.scope.bundle(&[id_of(&rel), id_of(&public)]).unwrap();
    assert_eq!(b.entries, vec![rel.clone()]);
    assert_eq!(b.key_entries, vec![m.device_entry(T0)]);
    assert!(EntryStore::get(&*f.store, &id_of(&rel)).unwrap().is_none());
    assert_eq!(f.scope.get(&id_of(&rel)).unwrap(), Some(rel.clone()));
    assert!(f.scope.get(&id_of(&public)).unwrap().is_none());
    let q = FindQuery { keys: FindKeys::Tracks(vec![PcmId([1; 32])]), authors_first: vec![], cursor: None, limit: 10 };
    assert!(f.store.find(&q).unwrap().bundle.entries.is_empty());
    assert_eq!(f.scope.find(&q).unwrap().bundle.entries, vec![rel.clone()]);

    // The record shows locally, with its group, and is never announced.
    let visible = f.store.visible_releases().unwrap();
    let g = visible.iter().find(|v| v.entry == id_of(&rel)).unwrap();
    assert_eq!(g.group, Some(f.id));
    assert_eq!(visible.iter().find(|v| v.entry == id_of(&public)).unwrap().group, None);
    assert_eq!(f.store.group_record_count(&f.id).unwrap(), 1);
    f.store.set_identity(&m.key()).unwrap();
    let ann = f.store.announces().unwrap();
    assert!(!ann.iter().any(|a| matches!(a, Announce::Toc(_))), "{ann:?}");
    assert_eq!(f.store.entry_info(&id_of(&rel)).unwrap().unwrap().group, Some(f.id));
    assert_eq!(f.store.entry_info(&id_of(&f.charter)).unwrap().unwrap().group, Some(f.id));
}

#[test]
fn membership_follows_the_founder() {
    let f = fixture();
    let (a, b) = (ident(11), ident(12));
    assert_eq!(f.members(), vec![f.founder.key()]);
    put(&f.scope, &a.device_entry(T0));
    put(&f.scope, &b.device_entry(T0));
    let ca = put(&f.scope, &member(&f.founder, &f.id, T0 + 20, &a, "Alex"));
    put(&f.scope, &peer(&a, &f.id, T0 + 21, 1, "Alex's laptop"));
    let rel = a.sign_in(T0 + 30, release(digital("Shared", &[1])), Some(&f.id));
    put(&f.scope, &rel);
    // A certificate by a member, not the founder, admits nobody; one by the founder for the founder is invalid.
    put(&f.scope, &member(&a, &f.id, T0 + 22, &b, "Bo"));
    let own = member(&f.founder, &f.id, T0 + 23, &f.founder, "me");
    assert!(matches!(f.scope.insert(&own).unwrap(), InsertOutcome::Invalid(_)));
    put(&f.scope, &peer(&b, &f.id, T0 + 24, 2, "Bo"));
    let mut want = vec![f.founder.key(), a.key()];
    want.sort();
    assert_eq!(f.members(), want);
    let nodes = f.store.group_nodes(&f.id).unwrap();
    assert_eq!(nodes.len(), 1, "Bo's node does not count");
    assert_eq!((nodes[0].author, nodes[0].peer.clone()), (a.key(), vec![1; 38]));
    assert_eq!(nodes[0].addrs, vec![vec![4, 127, 0, 0, 1]]);
    let rows = f.store.group_members(&f.id).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].founder && rows[0].member && rows[0].since == T0 + 10);
    assert_eq!((rows[1].key, rows[1].member, rows[1].name()), (a.key(), true, Some("Alex's laptop")));
    assert_eq!(rows[1].last, Some(ca));
    // A newer peer entry from the same device replaces the older one.
    put(&f.scope, &peer(&a, &f.id, T0 + 25, 3, "Alex"));
    let nodes = f.store.group_nodes(&f.id).unwrap();
    assert_eq!((nodes.len(), nodes[0].peer.clone()), (1, vec![3; 38]));

    // Removal: Alex's entries stay stored, but are hidden, not synced, not served.
    let un = put(&f.scope, &unmember(&f.founder, &f.id, T0 + 40, &a));
    assert_eq!(f.members(), vec![f.founder.key()]);
    assert!(f.store.group_nodes(&f.id).unwrap().is_empty());
    assert_eq!(f.store.group_record_count(&f.id).unwrap(), 0);
    assert!(!f.store.visible_releases().unwrap().iter().any(|v| v.entry == id_of(&rel)));
    assert!(synced(&f.scope, &[&a]).is_empty());
    assert!(f.scope.bundle(&[id_of(&rel)]).unwrap().entries.is_empty());
    assert_eq!(f.status(&rel), Status::Valid);
    let rows = f.store.group_members(&f.id).unwrap();
    assert_eq!((rows[1].member, rows[1].last, rows[1].since), (false, Some(un), T0 + 40));
    // The unmember entry itself is the founder's: it syncs.
    assert!(synced(&f.scope, &[&f.founder]).contains(&un));
    // Invited again: a newer certificate admits Alex again, entries and all.
    put(&f.scope, &member(&f.founder, &f.id, T0 + 50, &a, "Alex"));
    assert_eq!(f.members(), want);
    assert_eq!(f.store.group_record_count(&f.id).unwrap(), 1);
    // A retract never acts on membership entries.
    let r = f.founder.sign_in(T0 + 60, EntryBody::Retract(Retract { entry: un }), Some(&f.id));
    assert!(matches!(f.scope.insert(&r).unwrap(), InsertOutcome::Invalid(_)));
}

#[test]
fn retracts_and_supersedes_stay_in_their_group() {
    let f = fixture();
    let a = ident(11);
    put(&f.scope, &a.device_entry(T0));
    put(&f.scope, &member(&f.founder, &f.id, T0 + 20, &a, "Alex"));
    let public = a.sign(T0 + 30, release(digital("Public", &[1])));
    f.store.insert(&public).unwrap();
    // A group record superseding a public one leaves it alone.
    let mut r = digital("Public, fixed", &[1]);
    r.supersedes = Some(id_of(&public));
    let fixed = a.sign_in(T0 + 31, release(r), Some(&f.id));
    put(&f.scope, &fixed);
    let visible: Vec<EntryId> = f.store.visible_releases().unwrap().iter().map(|v| v.entry).collect();
    assert!(visible.contains(&id_of(&public)) && visible.contains(&id_of(&fixed)));
    // A group retract of a public record is invalid; of a group record, it hides it.
    let cross = a.sign_in(T0 + 32, EntryBody::Retract(Retract { entry: id_of(&public) }), Some(&f.id));
    assert!(matches!(f.scope.insert(&cross).unwrap(), InsertOutcome::Invalid(_)));
    let own = a.sign_in(T0 + 33, EntryBody::Retract(Retract { entry: id_of(&fixed) }), Some(&f.id));
    put(&f.scope, &own);
    let visible: Vec<EntryId> = f.store.visible_releases().unwrap().iter().map(|v| v.entry).collect();
    assert!(visible.contains(&id_of(&public)) && !visible.contains(&id_of(&fixed)));
    // A public retract of a group record is invalid too.
    let back = a.sign(T0 + 34, EntryBody::Retract(Retract { entry: id_of(&fixed) }));
    assert!(matches!(f.store.insert(&back).unwrap(), InsertOutcome::Invalid(_)));
    // A device entry carrying a group is invalid in that group's scope.
    let d = a.root.sign_entry_in(
        &Entry {
            v: 1,
            author: a.key(),
            signer: a.key(),
            ts: T0 + 35,
            body: EntryBody::Device(Device { key: ident(12).device.public(), label: None }),
        },
        Some(&f.id),
    );
    assert!(matches!(f.scope.insert(&d.unwrap()).unwrap(), InsertOutcome::Invalid(_)));
}

fn invite(f: &Fixture, token: u8, expires: u64) -> Invite {
    Invite {
        group: f.id,
        name: "Friday listening".into(),
        founder: f.founder.key(),
        peer: vec![1; 38],
        addrs: vec![],
        token: [token; 16],
        expires,
    }
}

#[test]
fn invites_work_once() {
    let f = fixture();
    let now = T0 + 3_600_000;
    let (xi, yi) = (ident(11), ident(12));
    let (x, y) = (xi.key(), yi.key());
    let i1 = invite(&f, 1, now + INVITE_LIFETIME_MS);
    f.store.add_group_invite(&i1, Some("Sam"), now).unwrap();
    f.store.add_group_invite(&invite(&f, 2, now + INVITE_LIFETIME_MS), None, now + 1).unwrap();
    f.store.add_group_invite(&invite(&f, 3, now + 1000), None, now + 2).unwrap();
    assert_eq!(f.store.claim_group_invite(&f.id, &[9; 16], &x).unwrap(), Err(InviteRefusal::Unknown));
    assert_eq!(f.store.claim_group_invite(&GroupId([9; 32]), &[1; 16], &x).unwrap(), Err(InviteRefusal::Unknown));
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &x).unwrap(), Ok(Some("Sam".into())));
    // Taken again by x while x is a member (its answer may have been lost), not once x was removed.
    put(&f.scope, &member(&f.founder, &f.id, T0 + 20, &xi, "Sam"));
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &x).unwrap(), Ok(Some("Sam".into())), "again by x");
    put(&f.scope, &unmember(&f.founder, &f.id, T0 + 21, &xi));
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &x).unwrap(), Err(InviteRefusal::Used), "x removed");
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &y).unwrap(), Err(InviteRefusal::Used));
    assert!(!f.store.cancel_group_invite(&f.id, &[1; 16]).unwrap());
    assert!(f.store.cancel_group_invite(&f.id, &[2; 16]).unwrap());
    assert_eq!(f.store.claim_group_invite(&f.id, &[2; 16], &y).unwrap(), Err(InviteRefusal::Cancelled));
    f.set_now(now + 2000);
    assert_eq!(f.store.claim_group_invite(&f.id, &[3; 16], &y).unwrap(), Err(InviteRefusal::Expired));
    assert!(!f.store.cancel_group_invite(&f.id, &[3; 16]).unwrap());
    let list = f.store.group_invites(&f.id).unwrap();
    let states: Vec<_> = list.iter().map(|i| (i.invite.token[0], i.state)).collect();
    assert_eq!(states, vec![(3, InviteState::Expired), (2, InviteState::Cancelled), (1, InviteState::Used)]);
    assert_eq!((list[2].used_by, list[2].name.as_deref()), (Some(x), Some("Sam")));
    assert_eq!(list[2].id, i1.id());
    // A claim given back is open again.
    f.store.release_group_invite(&[1; 16]).unwrap();
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &y).unwrap(), Ok(Some("Sam".into())));
    // Past its expiry, a used token is not taken again, even by its member.
    put(&f.scope, &member(&f.founder, &f.id, T0 + 22, &yi, "Sam"));
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &y).unwrap(), Ok(Some("Sam".into())));
    f.set_now(now + INVITE_LIFETIME_MS + 1);
    assert_eq!(f.store.claim_group_invite(&f.id, &[1; 16], &y).unwrap(), Err(InviteRefusal::Expired));
}

#[test]
fn members_named_as_their_groups_know_them() {
    let f = fixture();
    let (a, b) = (ident(11), ident(12));
    let of = |k: &TestIdentity| f.store.member_of(&k.key()).unwrap();
    // A group the node is not in names nobody.
    assert!(of(&f.founder).is_empty());
    f.store
        .add_private_group(&PrivateGroup {
            id: f.id,
            name: "Friday listening".into(),
            founder: f.founder.key(),
            identity: f.founder.key(),
            state: GroupState::Joined,
            folder: None,
            joined: T0 + 100,
            invite: None,
            error: None,
            created: None,
        })
        .unwrap();
    let named = |name: Option<&str>| {
        vec![MemberOf { group: f.id, group_name: "Friday listening".into(), name: name.map(str::to_owned) }]
    };
    // The founder: a member without a certificate, named by their peer entry once there is one.
    assert_eq!(of(&f.founder), named(None));
    put(&f.scope, &peer(&f.founder, &f.id, T0 + 11, 9, "Fay"));
    assert_eq!(of(&f.founder), named(Some("Fay")));
    // A member: the certificate's name, then their peer entry's.
    put(&f.scope, &a.device_entry(T0));
    put(&f.scope, &b.device_entry(T0));
    put(&f.scope, &member(&f.founder, &f.id, T0 + 20, &a, "Alex"));
    assert_eq!(of(&a), named(Some("Alex")));
    put(&f.scope, &peer(&a, &f.id, T0 + 21, 1, "Alexandra"));
    assert_eq!(of(&a), named(Some("Alexandra")));
    // Someone with a peer entry and no certificate is not a member.
    put(&f.scope, &peer(&b, &f.id, T0 + 22, 2, "Bo"));
    assert!(of(&b).is_empty());
    // Removed: no longer a member.
    put(&f.scope, &unmember(&f.founder, &f.id, T0 + 30, &a));
    assert!(of(&a).is_empty());
}

#[test]
fn groups_the_node_is_in() {
    let f = fixture();
    let g = PrivateGroup {
        id: f.id,
        name: "Friday listening".into(),
        founder: f.founder.key(),
        identity: ident(11).key(),
        state: GroupState::Joining,
        folder: Some("/music/Groups/Friday listening".into()),
        joined: T0 + 100,
        invite: Some(invite(&f, 1, T0 + INVITE_LIFETIME_MS)),
        error: None,
        created: None,
    };
    f.store.add_private_group(&g).unwrap();
    assert!(f.store.add_private_group(&g).is_err(), "in it already");
    let got = f.store.private_group(&f.id).unwrap().unwrap();
    assert_eq!(got, PrivateGroup { created: Some(T0 + 10), ..g.clone() });
    assert!(!got.is_founder());
    f.store.set_private_group_error(&f.id, Some("the founder's node does not answer")).unwrap();
    assert_eq!(f.store.private_groups().unwrap()[0].state, GroupState::Joining);
    f.store.set_private_group_state(&f.id, GroupState::Joined, None).unwrap();
    f.store.set_private_group_name(&f.id, "Fridays").unwrap();
    f.store.set_private_group_folder(&f.id, None).unwrap();
    let got = f.store.private_group(&f.id).unwrap().unwrap();
    assert_eq!(
        (got.state, got.name.as_str(), got.invite, got.folder, got.error),
        (GroupState::Joined, "Fridays", None, None, None)
    );
    // Leaving forgets the group and its entries.
    let a = ident(11);
    put(&f.scope, &member(&f.founder, &f.id, T0 + 20, &a, "Alex"));
    f.store.forget_private_group(&f.id).unwrap();
    assert!(f.store.private_groups().unwrap().is_empty());
    assert_eq!(f.store.state(&id_of(&f.charter)).unwrap(), EntryState::Unknown);
    assert!(f.store.group_members(&f.id).unwrap().is_empty());
    assert_eq!(f.store.state(&id_of(&f.founder.device_entry(T0))).unwrap(), EntryState::Held, "device entries stay");
}

#[test]
fn folders_and_blobs_by_scope() {
    use std::path::Path;
    use szn_store::{LibraryFile, Shares, TrackLocation};
    let f = fixture();
    let s = &f.store;
    let other = GroupId([9; 32]);
    // Folders shared publicly, with the group only, with both, and with nobody; one track in each.
    let public = s.add_root(Path::new("/public"), true).unwrap();
    let group = s.add_root(Path::new("/group"), false).unwrap();
    let both = s.add_root(Path::new("/both"), true).unwrap();
    let mine = s.add_root(Path::new("/mine"), false).unwrap();
    assert!(s.set_root_groups(group, &[f.id]).unwrap());
    assert!(s.set_root_groups(both, &[f.id, other]).unwrap());
    assert!(!s.set_root_groups(both, &[other, f.id]).unwrap(), "the same set");
    for (root, n) in [(public, 1u8), (group, 2), (both, 3), (mine, 4)] {
        let file = LibraryFile {
            root,
            path: "a.flac".into(),
            member: None,
            name: None,
            size: 1000,
            mtime_ms: 5,
            crc32: None,
            blake3: None,
            audio_hash: None,
        };
        let id = s.put_file(&file, 1).unwrap();
        let t = TrackLocation { start: 0, stop: None, pcm_id: PcmId([n; 32]), format: PcmFormat::CD, frames: 5000 };
        s.set_tracks(id, &[t]).unwrap();
    }
    let held = |shares: Shares| -> Vec<u8> {
        (1..=4u8).filter(|n| s.holds_track_in(&PcmId([*n; 32]), shares).unwrap()).collect()
    };
    assert_eq!(held(Shares::Public), [1, 3]);
    assert_eq!(held(Shares::Group(f.id)), [2, 3]);
    assert_eq!(held(Shares::Group(other)), [3]);
    assert_eq!(held(Shares::Group(GroupId([8; 32]))), Vec::<u8>::new());
    assert_eq!(held(Shares::Any), [1, 2, 3]);
    assert_eq!(held(Shares::All), [1, 2, 3, 4]);
    assert_eq!(s.locations_in(&PcmId([2; 32]), Shares::Group(f.id)).unwrap().len(), 1);
    assert!(s.locations_in(&PcmId([2; 32]), Shares::Public).unwrap().is_empty());
    // Removing a folder forgets whom it was shared with.
    s.remove_root(group).unwrap();
    let rg = s.root_groups().unwrap();
    assert!(rg.len() == 2 && rg.iter().all(|(r, _)| *r == both), "{rg:?}");

    // Stored blobs: one only a group record names, one a public record names too, one no entry names.
    let (only, shared, loose) = (BlobHash([0xa1; 32]), BlobHash([0xa2; 32]), BlobHash([0xa3; 32]));
    let files =
        |h: &[BlobHash]| -> Vec<(FileRole, BlobHash, u64)> { h.iter().map(|h| (FileRole::Cue, *h, 10)).collect() };
    // The group's record holds track 3, in a folder shared publicly too.
    let rec = f.founder.sign_in(
        T0 + 40,
        release(szn_model::conformance::test_release("Group", &pcm(&[3]), None, &files(&[only, shared]))),
        Some(&f.id),
    );
    put(&f.scope, &rec);
    let public_rec = f
        .founder
        .sign(T0 + 41, release(szn_model::conformance::test_release("Public", &pcm(&[1]), None, &files(&[shared]))));
    assert_eq!(s.insert(&public_rec).unwrap(), InsertOutcome::Stored);
    // The public node announces the public record's version, never the group record's.
    s.set_identity(&f.founder.key()).unwrap();
    let version =
        |e: &SignedEntry| s.visible_releases().unwrap().into_iter().find(|v| v.entry == id_of(e)).unwrap().version;
    let ann = s.announces().unwrap();
    assert!(ann.iter().any(|a| matches!(a, Announce::Version { id, .. } if *id == version(&public_rec))), "{ann:?}");
    assert!(!ann.iter().any(|a| matches!(a, Announce::Version { id, .. } if *id == version(&rec))), "{ann:?}");
    let blob = |h: &BlobHash, shares: Shares| s.blob_in(h, shares).unwrap();
    assert!(!blob(&only, Shares::Public), "only the group's record names it");
    assert!(blob(&only, Shares::Group(f.id)));
    assert!(!blob(&only, Shares::Group(other)));
    assert!(blob(&only, Shares::All) && blob(&only, Shares::Any));
    assert!(blob(&shared, Shares::Public) && blob(&shared, Shares::Group(f.id)));
    assert!(blob(&loose, Shares::Public) && !blob(&loose, Shares::Group(f.id)));
    // Once the group's record is gone, the blob is public again (the public record names only `shared`).
    s.forget_private_group(&f.id).unwrap();
    assert!(blob(&only, Shares::Public));
}
