//! Bug hunt (apps, APPS-24): `szn init` (`state::init`) all or nothing. A setup that fails part way, or is cut short,
//! must leave the data dir as it was, so that it can be set up again; it used to leave `identities/`, so the folder
//! "held a node" that could not start, and every new setup was refused.

#![allow(clippy::disallowed_methods, reason = "tests: plain files in a temp dir")]

use std::path::Path;

use szn_daemon::config::Config;
use szn_daemon::state::{self, Node, Paths, RootSource};

/// The names in a folder, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn new_identity(out: &Path) -> RootSource {
    RootSource::New { out: out.to_owned(), passphrase: None }
}

/// The node of a data dir, opened as the daemon opens it; panics when it cannot be.
fn open(paths: &Paths) -> std::sync::Arc<Node> {
    let config = paths.data.join("config.toml");
    Node::open(paths.clone(), Config::load(&config).unwrap(), config).unwrap()
}

/// The database cannot be made (here a folder is where it goes, as a full disk would refuse it): the data dir is left
/// as it was, the root key file of the identity never set up is not left behind, and once the space is back, the
/// setup works.
#[test]
fn hunt_apps_init_a_failed_init_leaves_the_data_dir_as_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let paths = Paths::new(&data);
    std::fs::create_dir_all(paths.store()).unwrap();
    std::fs::write(data.join("config.toml"), "mdns = false\nupnp = false\n").unwrap();
    let out = tmp.path().join("root.key");

    let e = state::init(&paths, new_identity(&out), Some("test".into()));
    assert!(e.is_err(), "the store could not be made");
    assert!(!paths.holds_node(), "a failed setup left a node behind");
    assert_eq!(names(&data), ["config.toml", "store.sqlite"], "the data dir is as it was");
    assert!(!out.exists(), "the root key file of an identity never set up was left");

    std::fs::remove_dir(paths.store()).unwrap();
    let r = state::init(&paths, new_identity(&out), Some("test".into())).unwrap();
    assert!(paths.holds_node());
    let node = open(&paths);
    assert_eq!(node.identity, r.identity);
    assert_eq!(node.locals().len(), 1);
}

/// A data dir the setup makes: a failure leaves no empty one behind.
#[test]
fn hunt_apps_init_a_failed_init_leaves_no_data_dir_it_made() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    // The root key file cannot be written: its folder does not exist.
    let out = tmp.path().join("no such folder").join("root.key");
    assert!(state::init(&Paths::new(&data), new_identity(&out), None).is_err());
    assert!(!data.exists(), "a failed setup left the data dir it made: {:?}", names(&data));
}

/// The process killed during a setup, before its end: the node is not in place yet (`identities.new/`, which says the
/// setup made the store). The next setup, here of another identity, makes a node that opens, with that identity
/// only; nothing of the one cut short is kept.
#[test]
fn hunt_apps_init_an_init_cut_short_does_not_spoil_the_next() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let paths = Paths::new(&data);
    state::init(&paths, new_identity(&tmp.path().join("a.key")), None).unwrap();
    // What a setup cut short just before its end leaves.
    std::fs::rename(paths.identities(), data.join("identities.new")).unwrap();
    std::fs::write(data.join("identities.new").join("store.made"), b"").unwrap();
    assert!(!paths.holds_node());

    let r = state::init(&paths, new_identity(&tmp.path().join("b.key")), None).unwrap();
    let node = open(&paths);
    assert_eq!(node.identity, r.identity);
    let held: Vec<_> = node.locals().iter().map(|l| l.identity).collect();
    assert_eq!(held, [r.identity], "the node holds the identity of the setup cut short too");
    assert!(!data.join("identities.new").exists());
}
