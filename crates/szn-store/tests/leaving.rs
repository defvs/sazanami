//! SPEC §6 "Leaving the replicated feeds": the feed of an author the node stops replicating goes at once, but for
//! the records the user downloaded or holds a track of, with their author's key entries, profile and retracts; the
//! unknown-author cache keeps its own rules; following again brings the feed back.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;

use common::*;
use szn_model::conformance::{T0, TestIdentity, id_of};
use szn_model::store::{EntryState, EntryStore, InsertOutcome};
use szn_model::*;
use szn_store::{Left, LibraryFile, Store, TrackLocation};

fn trust(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Trust(Trust { key: key.key(), note: None }))
}

fn untrust(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Untrust(KeyTarget { key: key.key() }))
}

fn block(by: &TestIdentity, ts: u64, key: &TestIdentity) -> SignedEntry {
    by.sign(ts, EntryBody::Block(Block { key: key.key(), reason: None }))
}

fn profile(by: &TestIdentity, ts: u64, name: &str) -> SignedEntry {
    by.sign(ts, EntryBody::Profile(Profile { name: name.into(), about: None, avatar: None }))
}

fn record(by: &TestIdentity, ts: u64, title: &str, track: u8) -> SignedEntry {
    by.sign(ts, release(digital(title, &[track])))
}

fn note(by: &TestIdentity, ts: u64, on: &SignedEntry) -> SignedEntry {
    by.sign(
        ts,
        EntryBody::Note(Note {
            target: NoteTarget::Entry(id_of(on)),
            kind: NoteKind::Comment,
            text: Some("nice".into()),
            fields: None,
            other: None,
        }),
    )
}

/// Puts tracks in a library folder of the store.
fn in_library(s: &Store, path: &str, tracks: &[u8]) {
    let root = s.add_root(Path::new("/music"), true).unwrap();
    let file = LibraryFile {
        root,
        path: path.into(),
        member: None,
        name: None,
        size: 1000,
        mtime_ms: 5,
        crc32: None,
        blake3: None,
        audio_hash: None,
    };
    let id = s.put_file(&file, 1).unwrap();
    let locs: Vec<TrackLocation> = tracks
        .iter()
        .enumerate()
        .map(|(i, &n)| TrackLocation {
            start: i as u64 * 1000,
            stop: Some(i as u64 * 1000 + 1000),
            pcm_id: PcmId([n; 32]),
            format: PcmFormat::CD,
            frames: 1000,
        })
        .collect();
    s.set_tracks(id, &locs).unwrap();
}

fn state(s: &Store, e: &SignedEntry) -> EntryState {
    s.state(&id_of(e)).unwrap()
}

fn visible_by(s: &Store, who: &TestIdentity) -> Vec<String> {
    let mut v: Vec<String> =
        s.visible_records(false).unwrap().into_iter().filter(|r| r.author == who.key()).map(|r| r.title).collect();
    v.sort();
    v
}

#[test]
fn unfollow_and_untrust_drop_the_feed_but_what_the_user_acted_on() {
    let s = TestStore::new();
    let me = user();
    let f = key3();
    let (b, c, d, u) = (ident(40), ident(41), ident(42), ident(43));
    s.set_identity(&me.key()).unwrap();
    s.add(&me.device_entry(T0));
    s.follow(&b.key()).unwrap();
    s.follow(&f.key()).unwrap();
    // The user follows and trusts b; b trusts c and d; f, also followed, trusts d.
    let my_trust = s.add(&trust(&me, T0 + 1, &b));
    let mine = record(&me, T0 + 2, "Mine", 1);
    s.add(&mine);
    for i in [&b, &f] {
        s.add(&i.device_entry(T0));
    }
    s.add(&trust(&b, T0 + 3, &c));
    s.add(&trust(&b, T0 + 4, &d));
    s.add(&trust(&f, T0 + 5, &d));
    for i in [&c, &d] {
        s.add(&i.device_entry(T0));
    }
    let b_profile = profile(&b, T0 + 6, "Bea");
    let held = record(&b, T0 + 10, "Held", 11);
    let downloaded = record(&b, T0 + 11, "Downloaded", 12);
    let other = record(&b, T0 + 12, "Other", 13);
    let gone_held = record(&b, T0 + 13, "Retracted", 14);
    let b_note = note(&b, T0 + 14, &other);
    let retract = b.sign(T0 + 15, EntryBody::Retract(Retract { entry: id_of(&gone_held) }));
    let c_record = record(&c, T0 + 16, "C's", 15);
    let d_record = record(&d, T0 + 17, "D's", 16);
    for e in [&b_profile, &held, &downloaded, &other, &gone_held, &b_note, &retract, &c_record, &d_record] {
        s.add(e);
    }
    // A record found by a lookup while its author was not replicated: the cache.
    s.add(&u.device_entry(T0));
    let found = record(&u, T0 + 18, "Found", 17);
    s.add(&found);
    // The user holds tracks of `held` (a library folder) and of `gone_held` (the download store), and downloads
    // `downloaded`.
    in_library(&s, "held.flac", &[11]);
    s.set_download_track(&PcmId([14; 32]), true).unwrap();
    s.keep(&id_of(&downloaded)).unwrap();
    assert_eq!(s.drop_unreplicated().unwrap(), Left::default(), "every author is replicated or cached");

    // Unfollowed, b is still trusted by the user and keeps its feed; its trusts no longer count, so c's feed goes (b
    // alone trusted c); d stays (f trusts d).
    s.unfollow(&b.key()).unwrap();
    assert_eq!(s.drop_unreplicated().unwrap(), Left { authors: 1, entries: 2, ..Left::default() });
    assert_eq!(visible_by(&s, &b), ["Downloaded", "Held", "Other"]);
    assert_eq!(state(&s, &c_record), EntryState::Unknown);

    // Untrusted too: b's feed goes.
    s.add(&untrust(&me, T0 + 20, &b));
    let left = s.drop_unreplicated().unwrap();
    assert_eq!((left.authors, left.entries), (1, 4), "{left:?}");
    // Newly kept: the record the user holds a track of, the one they hold a track of but b retracted, the retract,
    // b's profile and device entry (the downloaded record was kept already).
    assert_eq!(left.kept, 5, "{left:?}");
    assert_eq!(visible_by(&s, &b), ["Downloaded", "Held"]);
    for e in [&held, &downloaded, &gone_held, &retract, &b_profile, &b.device_entry(T0)] {
        assert_eq!(state(&s, e), EntryState::Held);
        assert!(s.entry_info(&id_of(e)).unwrap().unwrap().kept);
    }
    for e in [&other, &b_note, &trust(&b, T0 + 3, &c), &trust(&b, T0 + 4, &d), &c_record, &c.device_entry(T0)] {
        assert_eq!(state(&s, e), EntryState::Unknown, "{:?}", decode_entry(&e.entry_bytes).unwrap().body);
    }
    assert_eq!(s.profile(&b.key()).unwrap().unwrap().1.name, "Bea");
    assert!(!s.trust_sets().unwrap().is_trusted(&c.key()));
    // What stays: the user's entries, d's (still trusted), f's, and the cache.
    for e in [&mine, &d_record, &d.device_entry(T0), &trust(&f, T0 + 5, &d), &found, &u.device_entry(T0)] {
        assert_eq!(state(&s, e), EntryState::Held);
    }
    assert_eq!(s.entry_info(&my_trust).unwrap().unwrap().status, szn_store::Status::Valid);
    assert_eq!(s.drop_unreplicated().unwrap(), Left::default(), "once");
    assert_eq!(s.sync_items(&[b.key()]).unwrap().len(), 6, "what stays of b is in its reconciliation set");

    // Following b again: its feed comes back with the next sync.
    s.follow(&b.key()).unwrap();
    for e in [&other, &b_note] {
        assert_eq!(s.insert(e).unwrap(), InsertOutcome::Stored);
    }
    assert_eq!(s.drop_unreplicated().unwrap(), Left::default());
    assert_eq!(visible_by(&s, &b), ["Downloaded", "Held", "Other"]);
}

#[test]
fn a_block_drops_the_feed_and_a_cache_keeps_its_rules() {
    let s = TestStore::new();
    let me = user();
    let (b, u) = (ident(50), ident(51));
    s.set_identity(&me.key()).unwrap();
    s.add(&me.device_entry(T0));
    // A record of u found while u was not replicated, and one of b while b was followed.
    s.add(&u.device_entry(T0));
    let found = record(&u, T0 + 1, "Found", 21);
    s.add(&found);
    s.follow(&b.key()).unwrap();
    s.add(&b.device_entry(T0));
    let b_record = record(&b, T0 + 2, "B's", 22);
    s.add(&b_record);

    // The user follows u: its cached entries join the feed; unfollowed, they go like the rest of it.
    s.follow(&u.key()).unwrap();
    assert_eq!(s.drop_unreplicated().unwrap(), Left { joined: 2, ..Left::default() });
    s.unfollow(&u.key()).unwrap();
    assert_eq!(s.drop_unreplicated().unwrap(), Left { authors: 1, entries: 2, ..Left::default() });
    assert_eq!(state(&s, &found), EntryState::Unknown);

    // Found again by a lookup: cached, and a sweep leaves it.
    s.add(&u.device_entry(T0));
    s.add(&found);
    assert_eq!(s.drop_unreplicated().unwrap(), Left::default());
    assert_eq!(state(&s, &found), EntryState::Held);

    // b is blocked (unfollowed first: a followed key cannot be blocked): its feed goes.
    s.unfollow(&b.key()).unwrap();
    s.add(&block(&me, T0 + 3, &b));
    assert_eq!(s.drop_unreplicated().unwrap(), Left { authors: 1, entries: 2, ..Left::default() });
    assert_eq!(state(&s, &b_record), EntryState::Unknown);
}

#[test]
fn cached_records_keep_their_key_entries() {
    let s = TestStore::new();
    let me = user();
    let b = ident(55);
    s.set_identity(&me.key()).unwrap();
    s.add(&me.device_entry(T0));
    // b's device entry came with b's feed; a record of b's came from a lookup after b was unfollowed (before the
    // sweep ran).
    s.follow(&b.key()).unwrap();
    s.add(&b.device_entry(T0));
    let other = record(&b, T0 + 1, "Other", 31);
    s.add(&other);
    s.unfollow(&b.key()).unwrap();
    let found = record(&b, T0 + 2, "Found", 32);
    s.add(&found);
    assert_eq!(s.drop_unreplicated().unwrap(), Left { authors: 1, entries: 1, ..Left::default() });
    assert_eq!(state(&s, &other), EntryState::Unknown);
    assert_eq!(state(&s, &found), EntryState::Held);
    assert_eq!(state(&s, &b.device_entry(T0)), EntryState::Held, "the cached record needs it");
    assert_eq!(s.drop_unreplicated().unwrap(), Left::default());
}

/// A store from before the rule (no `cached` column): every entry it holds counts as a feed entry, so the feed of an
/// author unfollowed then is dropped at the first sweep.
#[test]
fn feeds_left_before_the_rule_go_at_the_first_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    let me = user();
    let b = ident(60);
    let (held, other);
    {
        let s = Store::open(&path).unwrap();
        s.set_identity(&me.key()).unwrap();
        s.insert(&me.device_entry(T0)).unwrap();
        s.insert(&b.device_entry(T0)).unwrap();
        s.insert(&profile(&b, T0 + 1, "Bo")).unwrap();
        held = record(&b, T0 + 2, "Held", 41);
        other = record(&b, T0 + 3, "Other", 42);
        s.insert(&held).unwrap();
        s.insert(&other).unwrap();
        in_library(&s, "held.flac", &[41]);
    }
    {
        // Back to before the rule: no `cached` column.
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("DROP INDEX entries_cached; ALTER TABLE entries DROP COLUMN cached;").unwrap();
    }
    let s = Store::open(&path).unwrap();
    let left = s.drop_unreplicated().unwrap();
    assert_eq!((left.authors, left.entries, left.kept), (1, 1, 3), "{left:?}");
    assert_eq!(s.state(&id_of(&other)).unwrap(), EntryState::Unknown);
    assert_eq!(s.state(&id_of(&held)).unwrap(), EntryState::Held);
    assert_eq!(s.profile(&b.key()).unwrap().unwrap().1.name, "Bo");
    assert_eq!(visible_by(&s, &b), ["Held"]);
}
