//! The library index: folders, files and ZIP members with raw name bytes, track locations, change detection, and
//! plain library files served as blobs.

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

#[cfg(unix)]
#[test]
fn non_utf8_paths() {
    use std::os::unix::ffi::OsStrExt;
    let s = TestStore::new();
    let raw = std::ffi::OsStr::from_bytes(&[b'/', b'm', 0x83, 0x65, 0xff]);
    let root = s.add_root(Path::new(raw), true).unwrap();
    let rel = PathBuf::from(std::ffi::OsStr::from_bytes(&[0x83, 0x58, b'.', b'f', b'l', b'a', b'c']));
    let mut f = file(root, "x", None);
    f.path = rel.clone();
    let id = s.put_file(&f, 1).unwrap();
    assert_eq!(s.roots().unwrap()[0].path, Path::new(raw));
    assert_eq!(s.file(root, &rel, None).unwrap().unwrap().0, id);
    s.set_tracks(id, &[track(1, 0, None)]).unwrap();
    assert_eq!(s.locations(&PcmId([1; 32]), true).unwrap()[0].0, FileRef::Path(Path::new(raw).join(&rel)));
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
