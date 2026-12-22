//! What the node serves peers from its library (SPEC §9, §10): the tracks and files of folders shared now, whatever
//! its caches hold, and what serving them costs.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use common::{have, ids_of, rip, row};
use szn_audio::pieces::LibraryPieces;
use szn_daemon::config::Config;
use szn_daemon::library::StoreLocator;
use szn_daemon::state::{self, Node, Paths, RootSource};
use szn_model::{BlobHash, BlobStore, ContentId, OutboardStore, PieceSource, TrackHolding};

/// A new node in `dir`.
fn node_in(dir: &Path) -> Arc<Node> {
    let data = dir.join("data");
    state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    std::fs::write(&config, "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\n").unwrap();
    Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap()
}

/// Security review H2: a track of a deflated ZIP member, decoded into the materialised track cache while its folder
/// was shared, is not served once the folder is un-shared (pieces, `Have`, outboards, and the folder's files as
/// blobs), and the caches drop their copies; playback over every folder still reads it, and the copy it makes is not
/// served either; shared again it is served, and removed it is not.
#[test]
fn unshared_and_removed_folders_are_not_served() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let node = node_in(t.path());
    let lib = t.path().join("lib");
    let r = rip(&t.path().join("src"), "tracks-flac8-eac");
    std::fs::create_dir_all(&lib).unwrap();
    let mut w = zip::ZipWriter::new(std::fs::File::create(lib.join("release.zip")).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    w.start_file("Release/01.flac", opts).unwrap();
    w.write_all(&std::fs::read(t.path().join("src").join(&r.audio[0])).unwrap()).unwrap();
    w.finish().unwrap();
    let notes = b"the release's notes\n".repeat(100);
    std::fs::write(lib.join("notes.txt"), &notes).unwrap();
    let notes = BlobHash(*blake3::hash(&notes).as_bytes());

    let root = node.library.add(&lib, true).unwrap();
    node.library.scan_all().unwrap();
    let pcm = node.store.files(root).unwrap().into_iter().find(|(_, f)| f.member.is_some()).map(|(id, _)| id).unwrap();
    let pcm = ids_of(&node.store, pcm)[0];
    row(&node.store, root, "notes.txt");
    let (serve, outboards) = szn_daemon::net::serving(&node).unwrap();
    let tracks = node.track_cache().unwrap();
    let ob = ContentId(pcm.0);

    // Shared: served, the member decoded into the track cache, its outboard and the notes' cached.
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_some());
    assert!(tracks.contains(&pcm), "a deflated member is served from its materialised copy");
    assert_eq!(serve.holding(&pcm).unwrap(), Some(TrackHolding::Complete));
    assert!(outboards.outboard(&ob, 0, 64).unwrap().is_some());
    assert!(outboards.outboard(&ContentId(notes.0), 0, 64).unwrap().is_some());
    assert!(node.blobs.size(&notes).unwrap().is_some());

    // Un-shared: nothing of it is served, and the caches hold none of it.
    szn_daemon::librarian::add(&node, &lib, false, false).unwrap();
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_none());
    assert_eq!(serve.holding(&pcm).unwrap(), None);
    assert!(outboards.outboard(&ob, 0, 64).unwrap().is_none());
    assert!(outboards.outboard(&ContentId(notes.0), 0, 64).unwrap().is_none());
    assert!(node.blobs.size(&notes).unwrap().is_none());
    assert!(!tracks.contains(&pcm), "the materialised copy is dropped");
    assert!(outboards.keys().is_empty(), "the outboards are dropped: {:?}", outboards.keys().len());

    // Playback (and rebuilds) read every folder: the track is decoded into the cache again, and that copy is not
    // served.
    let every = LibraryPieces::new(
        node.analyzer.clone(),
        Arc::new(StoreLocator::new(node.store.clone(), false)),
        node.track_cache().unwrap(),
    );
    assert!(every.piece_audio(&pcm, 0).unwrap().is_some());
    assert!(tracks.contains(&pcm));
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_none());
    assert_eq!(serve.holding(&pcm).unwrap(), None);
    assert!(outboards.outboard(&ob, 0, 64).unwrap().is_none());

    // Shared again: served from the copy; removed: not served, and the copy is dropped.
    szn_daemon::librarian::add(&node, &lib, true, false).unwrap();
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_some());
    assert!(outboards.outboard(&ob, 0, 64).unwrap().is_some());
    szn_daemon::librarian::remove(&node, &lib).unwrap();
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_none());
    assert_eq!(serve.holding(&pcm).unwrap(), None);
    assert!(outboards.outboard(&ob, 0, 64).unwrap().is_none());
    assert!(!tracks.contains(&pcm) && outboards.keys().is_empty());
}

/// Security review M14: a deflated ZIP member costs one whole decode or inflation, and the serving stores say so
/// before (so the responder runs such requests one at a time per asking peer) and not after: a track is decoded once
/// into the track cache, its outboard computed once, and a large file read by ranges is inflated once into the member
/// cache (not from its start at every read), which un-sharing empties.
#[test]
fn deflated_members_cost_one_decode() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let node = node_in(t.path());
    let lib = t.path().join("lib");
    let r = rip(&t.path().join("src"), "tracks-flac8-eac");
    std::fs::create_dir_all(&lib).unwrap();
    let flac = std::fs::read(t.path().join("src").join(&r.audio[0])).unwrap();
    let mut scan = Vec::with_capacity(3 << 20);
    let mut x = 0x2545_f491_4f6c_dd1du64;
    while scan.len() < (3 << 20) + 123 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        scan.extend_from_slice(&x.to_le_bytes()[..3]);
        scan.extend_from_slice(b"scan");
    }
    let mut w = zip::ZipWriter::new(std::fs::File::create(lib.join("release.zip")).unwrap());
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    w.start_file("Release/01.flac", deflated).unwrap();
    w.write_all(&flac).unwrap();
    w.start_file("Release/scan.bin", deflated).unwrap();
    w.write_all(&scan).unwrap();
    w.finish().unwrap();
    let mut w = zip::ZipWriter::new(std::fs::File::create(lib.join("stored.zip")).unwrap());
    let other = std::fs::read(t.path().join("src").join(&r.audio[1])).unwrap();
    w.start_file("Other/02.flac", stored).unwrap();
    w.write_all(&other).unwrap();
    w.finish().unwrap();
    let scan_hash = BlobHash(*blake3::hash(&scan).as_bytes());

    let root = node.library.add(&lib, true).unwrap();
    node.library.scan_all().unwrap();
    let files = node.store.files(root).unwrap();
    let member = |name: &[u8]| {
        let id = files.iter().find(|(_, f)| f.member.as_deref() == Some(name)).unwrap().0;
        ids_of(&node.store, id)[0]
    };
    let (pcm, seekable) = (member(b"Release/01.flac"), member(b"Other/02.flac"));
    let (serve, outboards) = szn_daemon::net::serving(&node).unwrap();

    // The deflated track: a whole decode until it is in the track cache, then none.
    assert!(serve.needs_decode(&pcm).unwrap());
    assert!(!serve.needs_decode(&seekable).unwrap(), "a stored FLAC member is read in place");
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_some());
    assert!(!serve.needs_decode(&pcm).unwrap());
    assert!(outboards.needs_decode(&ContentId(pcm.0)).unwrap());
    assert!(outboards.outboard(&ContentId(pcm.0), 0, 64).unwrap().is_some());
    assert!(!outboards.needs_decode(&ContentId(pcm.0)).unwrap());

    // The large deflated file: inflated once into the member cache, then read from there by ranges.
    let blobs = &node.blobs;
    assert!(blobs.needs_decode(&scan_hash).unwrap());
    let cached = t.path().join("data/cache/members").join(format!("{}.bin", hex::encode(scan_hash.0)));
    assert!(!cached.exists());
    let mut got = Vec::new();
    for k in 0..4u64 {
        got.extend(blobs.read(&scan_hash, k << 20, 1 << 20).unwrap().unwrap());
        assert!(cached.exists(), "inflated into the member cache at the first read");
    }
    assert_eq!(got, scan);
    assert!(!blobs.needs_decode(&scan_hash).unwrap());
    assert_eq!(std::fs::read(&cached).unwrap(), scan);

    // Un-shared: the inflated copy goes with the rest, and nothing is served.
    szn_daemon::librarian::add(&node, &lib, false, false).unwrap();
    assert!(!cached.exists(), "the member cache drops what no shared folder holds");
    assert!(blobs.read(&scan_hash, 0, 64).unwrap().is_none());
    assert!(!blobs.needs_decode(&scan_hash).unwrap() && !serve.needs_decode(&pcm).unwrap());
}

/// DATA-7: a download folder shared with nobody, set inside a shared library folder, takes the index of what it holds
/// at once; the caches drop their copies of it too, as when such a folder is added by hand.
#[test]
fn a_private_download_folder_inside_a_shared_one_empties_the_caches() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib = t.path().join("lib");
    let dl = lib.join("dl");
    std::fs::create_dir_all(&dl).unwrap();
    let r = rip(&t.path().join("src"), "tracks-flac8-eac");
    let mut w = zip::ZipWriter::new(std::fs::File::create(dl.join("release.zip")).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    w.start_file("Release/01.flac", opts).unwrap();
    w.write_all(&std::fs::read(t.path().join("src").join(&r.audio[0])).unwrap()).unwrap();
    w.finish().unwrap();
    let data = t.path().join("data");
    state::init(&Paths::new(&data), RootSource::New { out: t.path().join("root.key"), passphrase: None }, None)
        .unwrap();
    let config = data.join("config.toml");
    // A TOML string, so a Windows path's backslashes are escaped.
    let settings = format!(
        "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\ndownload_dir = {}\n\
         download_dir_shared = false\n",
        toml::Value::String(dl.display().to_string())
    );
    std::fs::write(&config, settings).unwrap();
    let node = Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap();

    let root = node.library.add(&lib, true).unwrap();
    node.library.scan_all().unwrap();
    let pcm = node.store.files(root).unwrap().into_iter().find(|(_, f)| f.member.is_some()).map(|(id, _)| id).unwrap();
    let pcm = ids_of(&node.store, pcm)[0];
    let (serve, _) = szn_daemon::net::serving(&node).unwrap();
    let tracks = node.track_cache().unwrap();
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_some());
    assert!(tracks.contains(&pcm), "a deflated member is served from its materialised copy");

    // The download folder is added as the node starts.
    szn_daemon::settings::add_download_dir(&node).unwrap();
    assert!(serve.piece_audio(&pcm, 0).unwrap().is_none(), "the download folder is shared with nobody");
    assert!(!tracks.contains(&pcm), "the materialised copy is dropped");
}
