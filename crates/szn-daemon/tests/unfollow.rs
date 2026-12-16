//! SPEC §6 "Leaving the replicated feeds", through the daemon: a feed synced from a peer, then unfollowed and
//! untrusted, leaves only the release the user downloaded in the Library; following again syncs the rest back; a
//! feed left while the daemon was stopped goes when it starts.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use common::daemon::Daemon;
use libp2p::PeerId;
use serde_json::{Value, json};
use szn_daemon::actions;
use szn_daemon::catalog::{self, query};
use szn_daemon::config::Config;
use szn_daemon::net::quota::QuotaEntries;
use szn_daemon::state::{self, Node, Paths, RootSource};
use szn_daemon::views::root_text;
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::store::{EntryState, EntryStore, InsertOutcome};
use szn_model::{BlobStore, EntryBody, PcmId, Profile, SignedEntry};
use szn_net::feed::{self, FeedSessions};
use szn_net::wire::FeedRequest;
use szn_store::Store;

fn node_in(dir: &Path) -> Arc<Node> {
    let data = dir.join("data");
    state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    std::fs::write(&config, "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\n").unwrap();
    Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap()
}

/// The feed of `b`: device entry, profile and three records.
fn feed_of(b: &TestIdentity) -> Vec<SignedEntry> {
    let mut v = vec![b.device_entry(T0), b.sign(T0 + 1, EntryBody::Profile(profile("Bea")))];
    for (n, title) in [(1u8, "Harbor Lights"), (2, "Collected Tides"), (3, "Kept Close")] {
        v.push(
            b.sign(T0 + 1 + n as u64, EntryBody::Release(Box::new(test_release(title, &[PcmId([n; 32])], None, &[])))),
        );
    }
    v
}

fn profile(name: &str) -> Profile {
    Profile { name: name.into(), about: None, avatar: None }
}

/// One sync round of `node` with a peer holding `peer`, as the daemon runs it (through the feed quotas), then the
/// check that ends a round. Returns the entries stored.
fn sync(rt: &tokio::runtime::Runtime, node: &Arc<Node>, peer: &Arc<Store>) -> usize {
    let quota = Arc::new(QuotaEntries::new(node.store.clone()));
    let plan = quota.refresh().unwrap();
    let sessions = Arc::new(FeedSessions::default());
    let me = PeerId::random();
    let mut stored = 0;
    for (n, (authors, types)) in plan.sessions().into_iter().enumerate() {
        let (sessions, server) = (sessions.clone(), peer.clone());
        let entries: Arc<dyn EntryStore> = quota.clone();
        let store: Arc<dyn BlobStore> = node.store.clone();
        let r = rt
            .block_on(feed::sync_typed(entries, store, authors, types, n as u64, move |req| {
                let (sessions, server) = (sessions.clone(), server.clone());
                async move {
                    Ok(match req {
                        FeedRequest::Reconcile { session, authors, msg, types } => sessions.reconcile_typed(
                            &*server,
                            me,
                            session,
                            &authors,
                            types.as_deref(),
                            &msg.0,
                            Instant::now(),
                        ),
                        FeedRequest::Get { ids } => feed::get(&*server, &*server, &ids),
                    })
                }
            }))
            .unwrap();
        stored += r.stored;
    }
    quota.refresh().unwrap();
    node.drop_unreplicated();
    stored
}

fn releases(node: &Arc<Node>) -> Value {
    let q: query::BrowseQuery = serde_json::from_value(json!({ "kind": "releases" })).unwrap();
    query::browse(node, &catalog::get(node).unwrap(), &q).unwrap()
}

fn titles(v: &Value) -> Vec<String> {
    let mut t: Vec<String> =
        v["items"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap().to_owned()).collect();
    t.sort();
    t
}

#[test]
fn unfollow_and_untrust_leave_only_the_download() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let b = TestIdentity::new(90);
    let peer = Arc::new(Store::open(&dir.path().join("peer.sqlite")).unwrap());
    let fed = feed_of(&b);
    peer.insert_all(&fed).unwrap();
    let key = root_text(&b.key());

    let node = node_in(&dir.path().join("me"));
    actions::follow(&node, &key, None).unwrap();
    actions::register(&node, "trust", &key, None, None).unwrap();
    assert_eq!(sync(&rt, &node, &peer), 5);
    assert_eq!(titles(&releases(&node)), ["Collected Tides", "Harbor Lights", "Kept Close"]);
    // The user downloads one of them (`Net::get` keeps its record).
    node.store.keep(&id_of(&fed[4])).unwrap();

    actions::unfollow(&node, &key).unwrap();
    assert_eq!(titles(&releases(&node)).len(), 3, "still trusted by the user");
    actions::register(&node, "untrust", &key, None, None).unwrap();
    let v = releases(&node);
    assert_eq!(titles(&v), ["Kept Close"]);
    assert_eq!(v["items"][0]["signer"]["name"], "Bea", "{v}");
    for e in &fed[2..4] {
        assert_eq!(node.store.state(&id_of(e)).unwrap(), EntryState::Unknown);
    }

    // Not replicated, b's feed is not synced, nor taken from a sync still running.
    assert_eq!(sync(&rt, &node, &peer), 0);
    let quota = QuotaEntries::new(node.store.clone());
    quota.refresh().unwrap();
    assert_eq!(quota.insert(&fed[2]).unwrap(), InsertOutcome::Known);
    assert_eq!(node.store.state(&id_of(&fed[2])).unwrap(), EntryState::Unknown);
    // A lookup still finds b's records: into the cache.
    assert_eq!(quota.lookups().insert(&fed[2]).unwrap(), InsertOutcome::Stored);
    assert_eq!(node.store.drop_unreplicated().unwrap(), szn_store::Left::default());
    assert_eq!(node.store.state(&id_of(&fed[2])).unwrap(), EntryState::Held);

    // Followed again: the rest comes back with the next round.
    actions::follow(&node, &key, None).unwrap();
    assert_eq!(sync(&rt, &node, &peer), 1);
    assert_eq!(titles(&releases(&node)), ["Collected Tides", "Harbor Lights", "Kept Close"]);
}

#[test]
fn a_daemon_drops_the_feeds_left_while_it_was_stopped() {
    let b = TestIdentity::new(91);
    let fed = feed_of(&b);
    let d = Daemon::start_with("", |data| {
        // An unfollow by an earlier version: b's feed stayed.
        let store = Store::open(&Paths::new(data).store()).unwrap();
        store.follow(&b.key()).unwrap();
        store.insert_all(&fed).unwrap();
        store.keep(&id_of(&fed[4])).unwrap();
        store.set_download_track(&PcmId([1; 32]), true).unwrap();
        store.unfollow(&b.key()).unwrap();
    });
    let v = d.get("/api/browse?kind=releases");
    let mut t: Vec<&str> = v["items"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect();
    t.sort();
    assert_eq!(t, ["Harbor Lights", "Kept Close"], "{v}");
}
