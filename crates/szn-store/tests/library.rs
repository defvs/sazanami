//! The library index: folders, files and ZIP members with raw name bytes, track locations, change detection, and
//! plain library files served as blobs.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::{Path, PathBuf};

use common::*;
use szn_model::codec::blob_hash;
use szn_model::*;
use szn_store::{LibraryFile, LibraryRoot, TrackLocation};

fn file(root: i64, path: &str, member: Option<&[u8]>) -> LibraryFile {
    LibraryFile {
        root,
        path: path.into(),
        member: member.map(<[u8]>::to_vec),
        name: None,
        size: 1000,
        mtime_ms: 5,
        crc32: member.map(|_| 0xdead_beef),
        blake3: None,
        audio_hash: None,
    }
}

fn track(n: u8, start: u64, stop: Option<u64>) -> TrackLocation {
    TrackLocation { start, stop, pcm_id: PcmId([n; 32]), format: PcmFormat::CD, frames: stop.unwrap_or(5000) - start }
}

#[test]
fn folders_files_and_tracks() {
    let s = TestStore::new();
    let music = s.add_root(Path::new("/music"), true).unwrap();
    let other = s.add_root(Path::new("/other"), false).unwrap();
    assert_eq!(s.add_root(Path::new("/music"), false).unwrap(), music, "the same folder again changes `shared`");
    s.add_root(Path::new("/music"), true).unwrap();
    assert_eq!(
        s.roots().unwrap(),
        [
            LibraryRoot { id: music, path: "/music".into(), shared: true },
            LibraryRoot { id: other, path: "/other".into(), shared: false }
        ]
    );

    // A cue-split image, two ZIP members whose names are CP932 bytes (not UTF-8), and a file in a private folder.
    let sjis_a: &[u8] = &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67, b'.', b'f', b'l', b'a', b'c'];
    let sjis_b: &[u8] = &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67, b'2', b'.', b'f', b'l', b'a', b'c'];
    let img = s.put_file(&file(music, "Album/image.flac", None), 1).unwrap();
    let mut a = file(music, "Album.zip", Some(sjis_a));
    a.name = Some("テスト.flac".into());
    let za = s.put_file(&a, 1).unwrap();
    let zb = s.put_file(&file(music, "Album.zip", Some(sjis_b)), 1).unwrap();
    let private = s.put_file(&file(other, "x.flac", None), 1).unwrap();
    assert_eq!(s.files(music).unwrap().len(), 3);
    assert_eq!(s.file(music, Path::new("Album.zip"), Some(sjis_a)).unwrap(), Some((za, a.clone())));
    assert_eq!(s.file(music, Path::new("Album.zip"), None).unwrap(), None);
    assert_eq!(s.file(music, Path::new("Album/image.flac"), None).unwrap().unwrap().0, img);

    s.set_tracks(img, &[track(1, 0, Some(1000)), track(2, 1000, None)]).unwrap();
    s.set_tracks(za, &[track(3, 0, None)]).unwrap();
    s.set_tracks(zb, &[track(1, 0, None)]).unwrap();
    s.set_tracks(private, &[track(4, 0, None)]).unwrap();
    assert_eq!(s.tracks(img).unwrap(), [track(1, 0, Some(1000)), track(2, 1000, None)]);
    let loc = s.locations(&PcmId([3; 32]), true).unwrap();
    assert_eq!(
        loc,
        [(FileRef::ZipMember { zip: "/music/Album.zip".into(), raw_name: sjis_a.to_vec() }, track(3, 0, None))]
    );
    let both = s.locations(&PcmId([1; 32]), false).unwrap();
    assert_eq!(both.len(), 2);
    assert_eq!(both[0].0, FileRef::Path("/music/Album/image.flac".into()));
    assert!(s.locations(&PcmId([4; 32]), true).unwrap().is_empty(), "private folders are not served");
    assert_eq!(s.locations(&PcmId([4; 32]), false).unwrap().len(), 1);
    assert!(s.in_library(&PcmId([4; 32])).unwrap());
    assert!(!s.in_library(&PcmId([9; 32])).unwrap());

    // Seen again unchanged: tracks kept. Changed (size, mtime or member CRC): tracks dropped.
    s.put_file(&file(music, "Album/image.flac", None), 2).unwrap();
    assert_eq!(s.tracks(img).unwrap().len(), 2);
    let mut changed = a.clone();
    changed.crc32 = Some(1);
    assert_eq!(s.put_file(&changed, 2).unwrap(), za);
    assert!(s.tracks(za).unwrap().is_empty());
    let mut touched = file(music, "Album/image.flac", None);
    touched.mtime_ms = 6;
    s.put_file(&touched, 2).unwrap();
    assert!(s.tracks(img).unwrap().is_empty());

    // A full scan at time 2 did not see `zb`: removed with its tracks.
    assert_eq!(s.remove_unseen(music, 2).unwrap(), 1);
    assert!(s.file(music, Path::new("Album.zip"), Some(sjis_b)).unwrap().is_none());
    assert!(!s.in_library(&PcmId([1; 32])).unwrap());
    s.remove_file(za).unwrap();
    assert_eq!(s.files(music).unwrap().len(), 1);
    s.remove_root(other).unwrap();
    assert!(!s.in_library(&PcmId([4; 32])).unwrap());
    assert_eq!(s.roots().unwrap().len(), 1);
}

#[test]
fn tracks_by_audio_hash() {
    let s = TestStore::new();
    let root = s.add_root(Path::new("/m"), true).unwrap();
    let mut f1 = file(root, "a.flac", None);
    f1.audio_hash = Some([7; 32]);
    let id1 = s.put_file(&f1, 1).unwrap();
    assert_eq!(s.tracks_by_audio_hash(&[7; 32]).unwrap(), None, "no tracks yet");
    s.set_tracks(id1, &[track(1, 0, None)]).unwrap();
    // The same audio with other tags: found without a decode.
    assert_eq!(s.tracks_by_audio_hash(&[7; 32]).unwrap(), Some(vec![track(1, 0, None)]));
    assert_eq!(s.tracks_by_audio_hash(&[8; 32]).unwrap(), None);
}

/// A library folder and a file name in it that are not Unicode: bytes that are not UTF-8 on Unix, unpaired surrogates
/// on Windows.
#[cfg(unix)]
fn odd_names() -> (PathBuf, PathBuf) {
    use std::os::unix::ffi::OsStrExt;
    let root = std::ffi::OsStr::from_bytes(&[b'/', b'm', 0x83, 0x65, 0xff]);
    let rel = std::ffi::OsStr::from_bytes(&[0x83, 0x58, b'.', b'f', b'l', b'a', b'c']);
    (root.into(), rel.into())
}

#[cfg(windows)]
fn odd_names() -> (PathBuf, PathBuf) {
    use std::os::windows::ffi::OsStringExt;
    let root = std::ffi::OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, b'm' as u16, 0xd800]);
    let rel = std::ffi::OsString::from_wide(&[0xdc00, b'.' as u16, b'f' as u16, b'l' as u16, b'a' as u16, b'c' as u16]);
    (root.into(), rel.into())
}

/// Paths are kept exactly, also when they are not Unicode.
#[test]
fn non_unicode_paths() {
    let s = TestStore::new();
    let (raw, rel) = odd_names();
    assert!(raw.to_str().is_none() && rel.to_str().is_none());
    let root = s.add_root(&raw, true).unwrap();
    let mut f = file(root, "x", None);
    f.path = rel.clone();
    let id = s.put_file(&f, 1).unwrap();
    assert_eq!(s.roots().unwrap()[0].path, raw);
    assert_eq!(s.file(root, &rel, None).unwrap().unwrap().0, id);
    s.set_tracks(id, &[track(1, 0, None)]).unwrap();
    assert_eq!(s.locations(&PcmId([1; 32]), true).unwrap()[0].0, FileRef::Path(raw.join(&rel)));
}

/// A plain library file with a known BLAKE3 is served as that blob, as long as it has its indexed size.
#[test]
fn library_files_as_blobs() {
    let s = TestStore::new();
    let dir = tempfile::tempdir().unwrap();
    let data = b"a cue sheet in the library".to_vec();
    std::fs::write(dir.path().join("a.cue"), &data).unwrap();
    let h = blob_hash(&data);
    let root = s.add_root(dir.path(), true).unwrap();
    let mut f = file(root, "a.cue", None);
    f.size = data.len() as u64;
    f.blake3 = Some(h.0);
    s.put_file(&f, 1).unwrap();
    assert_eq!(s.size(&h).unwrap(), Some(data.len() as u64));
    assert_eq!(BlobStore::get(&*s, &h).unwrap(), Some(data.clone()));
    assert_eq!(s.read(&h, 2, 3).unwrap().unwrap(), &data[2..5]);
    assert_eq!(s.stored_blobs().unwrap(), (0, 0), "not copied into the store");
    // A release referencing it gets the blob in its bundle.
    let a = ident(70);
    s.add(&a.device_entry(szn_model::conformance::T0));
    let r =
        szn_model::conformance::test_release("Cue", &pcm(&[1]), Some(&[0]), &[(FileRole::Cue, h, data.len() as u64)]);
    let id = s.add(&a.sign(szn_model::conformance::T0 + 1, release(r)));
    assert_eq!(s.bundle(&[id]).unwrap().blobs, [h]);
    // Changed in place to another size: no longer served.
    std::fs::write(dir.path().join("a.cue"), b"edited").unwrap();
    assert_eq!(s.size(&h).unwrap(), None);
    assert_eq!(BlobStore::get(&*s, &h).unwrap(), None);
}

/// What the daemon's library reads: files by BLAKE3 (members included, private folders left out on request),
/// stored blobs without library files, and track counts per folder.
#[test]
fn library_queries() {
    let s = TestStore::new();
    let shared = s.add_root(Path::new("/shared"), true).unwrap();
    let private = s.add_root(Path::new("/private"), false).unwrap();
    let mut log = file(shared, "Rip.zip", Some(b"Rip/rip.log"));
    log.blake3 = Some([5; 32]);
    let log_id = s.put_file(&log, 1).unwrap();
    let mut copy = file(private, "Rip/rip.log", None);
    copy.blake3 = Some([5; 32]);
    let copy_id = s.put_file(&copy, 1).unwrap();
    let h = BlobHash([5; 32]);
    let all = s.files_by_blake3(&h, false).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0], (LibraryRoot { id: shared, path: "/shared".into(), shared: true }, log_id, log));
    assert_eq!(all[1].1, copy_id);
    assert_eq!(s.files_by_blake3(&h, true).unwrap().len(), 1, "the private folder is left out");
    assert!(s.files_by_blake3(&BlobHash([6; 32]), false).unwrap().is_empty());

    // Stored blobs only: a library file with the hash is not one.
    assert_eq!(s.stored_blob_size(&h).unwrap(), None);
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let stored = s.put(&data).unwrap();
    assert_eq!(s.stored_blob_size(&stored).unwrap(), Some(data.len() as u64));
    assert_eq!(s.read_stored_blob(&stored, 1_048_570, 20).unwrap().unwrap(), &data[1_048_570..1_048_590]);
    assert_eq!(s.read_stored_blob(&stored, 2_999_990, 100).unwrap().unwrap(), &data[2_999_990..]);
    assert_eq!(s.read_stored_blob(&h, 0, 10).unwrap(), None);

    // Track counts: an image of two tracks and a copy of one of them.
    let img = s.put_file(&file(shared, "Rip/image.flac", None), 1).unwrap();
    let one = s.put_file(&file(shared, "Rip/one.flac", None), 1).unwrap();
    s.set_tracks(img, &[track(1, 0, Some(1000)), track(2, 1000, None)]).unwrap();
    s.set_tracks(one, &[track(1, 0, None)]).unwrap();
    s.set_tracks(copy_id, &[track(3, 0, None)]).unwrap();
    assert_eq!(s.track_stats(shared).unwrap(), szn_store::TrackStats { files: 2, tracks: 3, pcm_ids: 2 });
    assert_eq!(s.track_stats(private).unwrap(), szn_store::TrackStats { files: 1, tracks: 1, pcm_ids: 1 });
}

/// The user's visible records with their version's tracks (for import candidates).
#[test]
fn records_by_author() {
    let s = TestStore::new();
    let me = ident(71);
    let other = ident(72);
    s.add(&me.device_entry(szn_model::conformance::T0));
    s.add(&other.device_entry(szn_model::conformance::T0));
    let r1 = szn_model::conformance::test_release("One", &pcm(&[1, 2]), Some(&[0, 500]), &[]);
    let id1 = s.add(&me.sign(szn_model::conformance::T0 + 1, release(r1)));
    let r2 = szn_model::conformance::test_release("Two", &pcm(&[3]), None, &[]);
    let id2 = s.add(&me.sign(szn_model::conformance::T0 + 2, release(r2)));
    let r3 = szn_model::conformance::test_release("Three", &pcm(&[4]), None, &[]);
    s.add(&other.sign(szn_model::conformance::T0 + 3, release(r3)));
    let mut mine = s.records_by(&me.key()).unwrap();
    mine.sort();
    let mut want = vec![(id1, pcm(&[1, 2])), (id2, pcm(&[3]))];
    want.sort();
    assert_eq!(mine, want);
    // A retracted record is no longer listed.
    s.add(&me.sign(szn_model::conformance::T0 + 4, EntryBody::Retract(Retract { entry: id2 })));
    assert_eq!(s.records_by(&me.key()).unwrap(), [(id1, pcm(&[1, 2]))]);
    assert!(s.records_by(&ident(73).key()).unwrap().is_empty());
}
