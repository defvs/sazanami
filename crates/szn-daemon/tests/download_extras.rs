//! The files a download writes besides the release's tracks (SPEC §10, "Downloads"): the library indexes them as
//! non-audio files, hashed only.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use common::{have, rip};
use szn_audio::rebuild::Options;
use szn_daemon::config::Config;
use szn_daemon::state::{self, Node, Paths, RootSource};
use szn_model::conformance::test_release;
use szn_model::{BlobHash, FileRole};
use szn_store::Store;

/// A new node in `dir`.
fn node_in(dir: &Path) -> Arc<Node> {
    let data = dir.join("data");
    state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    std::fs::write(&config, "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\n").unwrap();
    Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap()
}

fn hash(b: &[u8]) -> BlobHash {
    BlobHash(*blake3::hash(b).as_bytes())
}

/// The tracks indexed for a plain file, or for a ZIP member, of folder `root`, and whether its raw-audio key was
/// computed.
fn indexed(store: &Store, root: i64, path: &str, member: Option<&str>) -> (usize, bool) {
    let rel: std::path::PathBuf = path.split('/').collect();
    let (id, row) = store
        .file(root, &rel, member.map(str::as_bytes))
        .unwrap()
        .unwrap_or_else(|| panic!("{path} {member:?} is not indexed"));
    assert!(row.blake3.is_some(), "{path} {member:?} is hashed");
    (store.tracks(id).unwrap().len(), row.audio_hash.is_some())
}

/// A WAV file of a short tone.
fn wav() -> Vec<u8> {
    let frames = 8820u32;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + frames * 4).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&[1, 0, 2, 0]);
    w.extend_from_slice(&44100u32.to_le_bytes());
    w.extend_from_slice(&(44100u32 * 4).to_le_bytes());
    w.extend_from_slice(&[4, 0, 16, 0]);
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(frames * 4).to_le_bytes());
    for i in 0..frames {
        let s = ((i as f64 * 0.0627).sin() * 8000.0) as i16;
        w.extend_from_slice(&s.to_le_bytes());
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// Changes one byte of a FLAC file's metadata (its padding, else its vendor string), so that it decodes the same.
fn edit_metadata(flac: &mut [u8]) {
    let mut p = 4;
    let mut vendor = None;
    loop {
        let (last, kind) = (flac[p] & 0x80 != 0, flac[p] & 0x7f);
        let len = u32::from_be_bytes([0, flac[p + 1], flac[p + 2], flac[p + 3]]) as usize;
        if kind == 1 && len > 0 {
            flac[p + 4] ^= 1;
            return;
        }
        if kind == 4 && len > 4 && flac[p + 4..p + 8] != [0; 4] {
            vendor = Some(p + 8);
        }
        assert!(!last || vendor.is_some(), "no metadata to change");
        if last {
            flac[vendor.unwrap()] ^= 1;
            return;
        }
        p += 4 + len;
    }
}

/// Security review H3: the files a download writes besides the release's tracks (extras) are recorded before they
/// are written, and the library scan indexes them as non-audio files, hashed only: FLAC and WAV bytes among them
/// (whatever their names) are never detected, keyed or decoded and never become tracks, and a cue sheet among them
/// does not slice the release's tracks. Moved within the library or put in a ZIP they stay extras; changed by the user
/// they are the user's own file again, read as audio. The download's tracks, and the user's own files (even when a
/// record lists their bytes as an extra), are read as before.
#[test]
fn download_extras_are_never_read_as_audio() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let node = node_in(t.path());
    let src = t.path().join("src");
    let r = rip(&src, "tracks-flac8-eac");
    let n = r.audio.len();
    assert!(n >= 3);
    let track = std::fs::read(src.join(&r.audio[n - 1])).unwrap();
    let mut bonus = std::fs::read(src.join(&r.audio[n - 2])).unwrap();
    let own = std::fs::read(src.join(&r.audio[n - 3])).unwrap();
    let notes = wav();
    let cue = b"FILE \"01.flac\" WAVE\r\n  TRACK 01 AUDIO\r\n    INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    INDEX 01 00:00:05\r\n";

    // The user's own file is in the library first.
    let lib = t.path().join("lib");
    std::fs::create_dir_all(lib.join("Mine")).unwrap();
    std::fs::write(lib.join("Mine/own.flac"), &own).unwrap();
    let root = node.library.add(&lib, true).unwrap();
    node.library.scan_all().unwrap();
    assert_eq!(indexed(&node.store, root, "Mine/own.flac", None), (1, true));

    // A download of a release whose extras are a FLAC file, a WAV file, a cue sheet slicing the release's track, and
    // the bytes of the user's own file.
    let files = [
        (FileRole::Other, hash(&bonus), bonus.len() as u64),
        (FileRole::Other, hash(&notes), notes.len() as u64),
        (FileRole::Cue, hash(cue), cue.len() as u64),
        (FileRole::Other, hash(&own), own.len() as u64),
    ];
    let release = test_release("Album", &[r.tracks.last().unwrap().pcm_id.unwrap()], None, &files);
    szn_daemon::net::jobs::record_extras(&node, &release, None, &Options::default()).unwrap();
    let extra = |b: &[u8]| node.store.is_download_extra(&hash(b).0, b.len() as u64).unwrap();
    assert!(extra(&bonus) && extra(&notes) && extra(cue));
    assert!(!extra(&own), "the bytes of an audio file the library holds are not recorded");
    let album = lib.join("Album");
    std::fs::create_dir_all(&album).unwrap();
    std::fs::write(album.join("01.flac"), &track).unwrap();
    std::fs::write(album.join("bonus.flac"), &bonus).unwrap();
    std::fs::write(album.join("notes.txt"), &notes).unwrap();
    std::fs::write(album.join("Album.cue"), cue).unwrap();
    std::fs::write(album.join("own.flac"), &own).unwrap();
    let decodes = node.library.decodes();
    node.library.scan_all().unwrap();
    assert_eq!(indexed(&node.store, root, "Album/bonus.flac", None), (0, false), "an extra is hashed only");
    assert_eq!(indexed(&node.store, root, "Album/notes.txt", None), (0, false));
    assert_eq!(indexed(&node.store, root, "Album/Album.cue", None), (0, false));
    assert_eq!(indexed(&node.store, root, "Album/01.flac", None), (1, true), "the track, not sliced by the extra cue");
    assert_eq!(indexed(&node.store, root, "Album/own.flac", None), (1, true));
    assert!(node.library.decodes() - decodes <= 2, "the track and the user's file at most");

    // Moved within the library, and put in a ZIP: still extras.
    std::fs::create_dir_all(lib.join("Moved")).unwrap();
    std::fs::rename(&album, lib.join("Moved/Album")).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(lib.join("Zipped.zip")).unwrap());
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("Z/01.flac", stored).unwrap();
    z.write_all(&track).unwrap();
    z.start_file("Z/bonus.flac", deflated).unwrap();
    z.write_all(&bonus).unwrap();
    z.start_file("Z/notes.txt", stored).unwrap();
    z.write_all(&notes).unwrap();
    z.start_file("Z/Album.cue", deflated).unwrap();
    z.write_all(cue).unwrap();
    z.finish().unwrap();
    let decodes = node.library.decodes();
    node.library.scan_all().unwrap();
    assert_eq!(indexed(&node.store, root, "Moved/Album/bonus.flac", None), (0, false));
    assert_eq!(indexed(&node.store, root, "Moved/Album/notes.txt", None), (0, false));
    assert_eq!(indexed(&node.store, root, "Moved/Album/01.flac", None), (1, true));
    assert_eq!(indexed(&node.store, root, "Zipped.zip", Some("Z/bonus.flac")), (0, false));
    assert_eq!(indexed(&node.store, root, "Zipped.zip", Some("Z/notes.txt")), (0, false));
    assert_eq!(indexed(&node.store, root, "Zipped.zip", Some("Z/01.flac")), (1, true));
    assert_eq!(node.library.decodes(), decodes, "the moved track is found by its raw-audio key");

    // Changed by the user: their own file, read as audio.
    edit_metadata(&mut bonus);
    std::fs::write(lib.join("Moved/Album/bonus.flac"), &bonus).unwrap();
    node.library.scan_all().unwrap();
    assert_eq!(indexed(&node.store, root, "Moved/Album/bonus.flac", None), (1, true));
}
