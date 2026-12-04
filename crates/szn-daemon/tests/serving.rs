//! What the node serves peers from its library (SPEC §9, §10): the tracks and files of folders shared now, whatever
//! its caches hold.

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
