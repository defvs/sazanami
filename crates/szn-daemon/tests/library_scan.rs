//! Library scans, identify, candidates, the track locator and library blobs, on synthetic rips (`szn_fixtures`).
//! Tests that need the `flac` or `metaflac` tool skip with a message when it is missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use common::*;
use szn_audio::track::TrackLocator;
use szn_daemon::library::{CandidateKind, LibraryBlobs, LibraryConfig, StoreLocator, Via, held};
use szn_fixtures::{Codec, RipSpec, sample_disc, zip_dir};
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::store::{EntryStore, InsertOutcome};
use szn_model::{BlobHash, BlobStore, EntryBody, FileRef, PcmFormat, PcmId};

fn metaflac(args: &[&str], file: &Path) {
    let ok = Command::new("metaflac").args(args).arg(file).status().unwrap().success();
    assert!(ok, "metaflac {args:?} failed");
}

fn blob_hash(b: &[u8]) -> BlobHash {
    BlobHash(*blake3::hash(b).as_bytes())
}

/// An image rip (with its cue) gives the tracks of the same disc ripped as tracks, track 0 included, from a folder
/// and from a ZIP file, decoding the image once.
#[test]
fn image_and_tracks_give_the_same_tracks() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let tracks = rip(&lib_dir.join("Tracks Rip"), "tracks-flac8-eac");
    let src = t.path().join("src/Image Rip");
    let image = rip(&src, "image-flac0-eac");
    copy_dir(&src, &lib_dir.join("Image Rip"));
    zip_dir(&src, &lib_dir.join("Image Rip.zip"), Some("Image Rip")).unwrap();
    let want = rip_ids(&tracks);
    assert_eq!(want.len(), 4, "the sample disc has an HTOA and three tracks");
    assert_eq!(rip_ids(&image), want);

    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    let rep = lib.scan(root).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    eprintln!("first scan: {rep:?}");

    assert_eq!(ids_where(&store, root, |f| f.path.starts_with("Tracks Rip")), want);
    let (id, _) = row(&store, root, &format!("Image Rip/{}", image.audio[0]));
    let img = store.tracks(id).unwrap();
    assert_eq!(img.len(), 4);
    for (got, t) in img.iter().zip(&image.tracks) {
        assert_eq!((got.start, got.pcm_id, got.frames), (t.start, t.pcm_id.unwrap(), t.frames), "track {}", t.n);
    }
    assert_eq!(img[0].start, 0, "track 0 starts the image");
    assert_eq!(img[3].stop, None, "the last track runs to the end");
    assert_eq!(ids_where(&store, root, |f| f.member.is_some()), want, "the image in the ZIP file");
    // Four track files and the image decoded; the ZIP's image has the same raw audio bytes.
    assert_eq!((rep.decoded, rep.reused), (5, 1));
    // Files: 4 + cue + log, 1 + cue + log, and the ZIP's 3 members.
    assert_eq!((rep.seen, rep.indexed, rep.zips_read), (12, 12, 1));

    let st = lib.status().unwrap();
    assert_eq!((st[0].files, st[0].zips, st[0].audio_files, st[0].tracks, st[0].pcm_ids), (12, 1, 6, 12, 4));
    assert!(st[0].scanning.is_none() && st[0].last_report.is_some() && st[0].errors.is_empty());

    // Nothing changed: no file is read, no ZIP listed.
    let rep2 = lib.scan(root).unwrap();
    assert_eq!((rep2.files_read, rep2.zips_read, rep2.decoded, rep2.indexed, rep2.removed), (0, 0, 0, 0, 0));
    assert_eq!((rep2.seen, rep2.unchanged), (12, 12));
}

/// A retagged file and a moved one are found again by their raw audio key, without decoding; a deleted one leaves
/// the index.
#[test]
fn retag_move_and_delete() {
    if !have("flac") || !have("metaflac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let r = rip(&lib_dir.join("Rip"), "tracks-flac8-eac");
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();
    let lib_dir = szn_sys::path::canonical(&lib_dir).unwrap();
    let before: Vec<Vec<PcmId>> =
        r.audio.iter().map(|a| ids_of(&store, row(&store, root, &format!("Rip/{a}")).0)).collect();

    let retagged = lib_dir.join("Rip").join(&r.audio[1]);
    let size = std::fs::metadata(&retagged).unwrap().len();
    metaflac(&["--remove-tag=TITLE", "--set-tag=TITLE=Another Title", "--set-tag=COMMENT=retagged"], &retagged);
    metaflac(&["--add-padding=70000"], &retagged);
    assert_ne!(std::fs::metadata(&retagged).unwrap().len(), size);
    std::fs::create_dir(lib_dir.join("Moved")).unwrap();
    std::fs::rename(lib_dir.join("Rip").join(&r.audio[2]), lib_dir.join("Moved").join("Renamed.flac")).unwrap();

    let decodes = lib.decodes();
    let rep = lib.scan(root).unwrap();
    eprintln!("after a retag and a move: {rep:?}");
    assert_eq!(lib.decodes(), decodes, "nothing decoded");
    assert_eq!((rep.decoded, rep.reused, rep.indexed, rep.removed), (0, 2, 2, 1));
    assert_eq!(ids_of(&store, row(&store, root, &format!("Rip/{}", r.audio[1])).0), before[1]);
    assert_eq!(ids_of(&store, row(&store, root, "Moved/Renamed.flac").0), before[2]);
    assert_eq!(places(&store, &before[2][0]), [lib_dir.join("Moved").join("Renamed.flac").display().to_string()]);

    std::fs::remove_file(lib_dir.join("Rip").join(&r.audio[3])).unwrap();
    let rep = lib.scan(root).unwrap();
    assert_eq!((rep.removed, rep.files_read), (1, 0));
    assert!(places(&store, &before[3][0]).is_empty());
    assert!(store.file(root, &rel(&format!("Rip/{}", r.audio[3])), None).unwrap().is_none());

    // A removed folder leaves the index; scanning it again does nothing.
    lib.remove(root).unwrap();
    assert!(lib.status().unwrap().is_empty());
    assert!(places(&store, &before[1][0]).is_empty());
    assert!(lib.scan(root).is_err());
    assert!(lib.scan_all().unwrap().is_empty());
}

/// A library folder added inside one already scanned takes its files over at once, with no decode (DATA-7): the next
/// scan of the outer folder finds nothing to drop, even when they were all it held (it does not look emptied).
#[test]
fn folder_added_inside_takes_its_files() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let outer_dir = t.path().join("Music");
    let r = rip(&outer_dir.join("Albums").join("Rip"), "tracks-flac8-eac");
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let outer = lib.add(&outer_dir, true).unwrap();
    lib.scan(outer).unwrap();
    let n = store.files(outer).unwrap().len();
    assert!(n > 0);

    let inner = lib.add(&outer_dir.join("Albums"), true).unwrap();
    assert!(store.files(outer).unwrap().is_empty());
    assert_eq!(store.files(inner).unwrap().len(), n);
    let decodes = lib.decodes();
    lib.scan(inner).unwrap();
    assert_eq!(lib.decodes(), decodes);
    let rep = lib.scan(outer).unwrap();
    assert_eq!(rep.removed, 0, "{rep:?}");
    assert!(store.files(outer).unwrap().is_empty());
    let inner_dir = szn_sys::path::canonical(outer_dir.join("Albums")).unwrap();
    let pcm = ids_of(&store, row(&store, inner, &format!("Rip/{}", r.audio[0])).0)[0];
    assert_eq!(places(&store, &pcm), [inner_dir.join("Rip").join(&r.audio[0]).display().to_string()]);
}

/// A file v1 refuses is indexed without tracks, with the reason in the report, and not read again.
#[test]
fn refused_files() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let r = rip(&lib_dir.join("Refused"), "flac-20-bit");
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, false).unwrap();
    let rep = lib.scan(root).unwrap();
    assert_eq!(rep.errors.len(), 1, "{:?}", rep.errors);
    assert!(rep.errors[0].path.ends_with(&r.audio[0]));
    eprintln!("refused: {}", rep.errors[0]);
    let (id, f) = row(&store, root, &format!("Refused/{}", r.audio[0]));
    assert!(store.tracks(id).unwrap().is_empty() && f.blake3.is_none());
    assert_eq!(lib.status().unwrap()[0].errors, rep.errors);
    let rep = lib.scan(root).unwrap();
    assert_eq!((rep.files_read, rep.decoded), (0, 0));
}

/// A cue sheet added beside an image makes the next scan cut it into tracks.
#[test]
fn cue_added_later() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let image = rip(&lib_dir.join("Image"), "image-flac0-eac");
    let cue = lib_dir.join("Image").join(image.cue.as_ref().unwrap());
    let aside = t.path().join("aside.cue");
    std::fs::rename(&cue, &aside).unwrap();
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();
    let id = row(&store, root, &format!("Image/{}", image.audio[0])).0;
    assert_eq!(store.tracks(id).unwrap().len(), 1);
    std::fs::rename(&aside, &cue).unwrap();
    let rep = lib.scan_paths(std::slice::from_ref(&cue)).unwrap();
    assert_eq!(rep.decoded, 1);
    assert_eq!(ids_of(&store, id).into_iter().collect::<BTreeSet<_>>(), rip_ids(&image));
    std::fs::remove_file(&cue).unwrap();
    lib.scan_paths(std::slice::from_ref(&cue)).unwrap();
    assert_eq!(store.tracks(id).unwrap().len(), 1, "the whole file again");
}

/// The locator gives FLAC files first, deflated ZIP members last, and leaves out folders that are not shared.
#[test]
fn locator() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let (a, b) = (t.path().join("shared"), t.path().join("private"));
    let r = rip(&a.join("Rip"), "tracks-flac8-eac");
    copy_dir(&a.join("Rip"), &b.join("Rip"));
    let track = a.join("Rip").join(&r.audio[1]);
    // A ZIP file holding the same track deflated.
    let mut w = zip::ZipWriter::new(std::fs::File::create(a.join("deflated.zip")).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    w.start_file("Deflated/track.flac", opts).unwrap();
    w.write_all(&std::fs::read(&track).unwrap()).unwrap();
    w.finish().unwrap();

    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let ra = lib.add(&a, true).unwrap();
    let rb = lib.add(&b, false).unwrap();
    lib.scan_all().unwrap();
    let pcm = ids_of(&store, row(&store, ra, &format!("Rip/{}", r.audio[1])).0)[0];
    assert_eq!(ids_of(&store, row(&store, rb, &format!("Rip/{}", r.audio[1])).0)[0], pcm);

    let shared = StoreLocator::new(store.clone(), true).locate(&pcm).unwrap();
    assert_eq!(shared.len(), 2);
    assert_eq!(shared[0].file, FileRef::Path(szn_sys::path::canonical(&track).unwrap()));
    assert!(matches!(&shared[1].file, FileRef::ZipMember { raw_name, .. } if raw_name == b"Deflated/track.flac"));
    let all = StoreLocator::new(store.clone(), false).locate(&pcm).unwrap();
    assert_eq!(all.len(), 3);
    assert!(matches!(&all[2].file, FileRef::ZipMember { .. }), "the deflated member last");
    assert!(all.iter().all(|l| l.frames == r.tracks[1].frames && l.start == 0 && l.format == PcmFormat::CD));

    // Files deleted while their index is kept (as for a folder that is now empty) are left out, and a track whose
    // files are all gone is not held.
    std::fs::remove_file(b.join("Rip").join(&r.audio[1])).unwrap();
    std::fs::remove_file(a.join("deflated.zip")).unwrap();
    assert_eq!(store.locations(&pcm, false).unwrap().len(), 3, "the index is unchanged");
    let left = StoreLocator::new(store.clone(), false).locate(&pcm).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].file, FileRef::Path(szn_sys::path::canonical(&track).unwrap()));
    assert!(held(&store, &pcm).unwrap());
    std::fs::remove_file(&track).unwrap();
    assert!(StoreLocator::new(store.clone(), false).locate(&pcm).unwrap().is_empty());
    assert!(!held(&store, &pcm).unwrap());
}

/// Logs and scans are served by BLAKE3 from a ZIP file and from a plain folder, only from shared folders, and not
/// once the file changed.
#[test]
fn blobs() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("src/Rip");
    let r = rip(&src, "tracks-flac8-eac");
    std::fs::create_dir(src.join("Scans")).unwrap();
    let scan: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(src.join("Scans/front.jpg"), &scan).unwrap();
    let log = std::fs::read(src.join(r.log.as_ref().unwrap())).unwrap();
    let (plain, zipped) = (t.path().join("plain"), t.path().join("zipped"));
    copy_dir(&src, &plain.join("Rip"));
    std::fs::create_dir(&zipped).unwrap();
    zip_dir(&src, &zipped.join("Rip.zip"), Some("Rip")).unwrap();

    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    lib.add(&plain, false).unwrap();
    lib.add(&zipped, true).unwrap();
    lib.scan_all().unwrap();
    let blobs = LibraryBlobs::new(store.clone());
    let (hl, hs) = (blob_hash(&log), blob_hash(&scan));
    let check = |from: &str| {
        assert_eq!(blobs.size(&hl).unwrap(), Some(log.len() as u64), "{from}");
        assert_eq!(blobs.get(&hl).unwrap().as_deref(), Some(&log[..]), "{from}");
        assert_eq!(blobs.get(&hs).unwrap().as_deref(), Some(&scan[..]), "{from}");
        assert_eq!(blobs.read(&hs, 1000, 5000).unwrap().as_deref(), Some(&scan[1000..6000]), "{from}");
        assert_eq!(blobs.read(&hl, 10, 100).unwrap().as_deref(), Some(&log[10..110]), "{from}");
        assert_eq!(blobs.read(&hs, 299_990, 100).unwrap().as_deref(), Some(&scan[299_990..]), "{from}");
    };
    check("the ZIP file (log deflated, scan stored)");
    lib.add(&zipped, false).unwrap();
    assert_eq!(blobs.get(&hl).unwrap(), None, "no shared folder holds it");
    lib.add(&plain, true).unwrap();
    check("the plain folder");

    // Changed after indexing.
    let mut f = std::fs::OpenOptions::new().append(true).open(plain.join("Rip").join(r.log.as_ref().unwrap())).unwrap();
    f.write_all(b"\r\n").unwrap();
    drop(f);
    assert_eq!(blobs.get(&hl).unwrap(), None);
    assert_eq!(blobs.read(&hl, 0, 10).unwrap(), None);
    assert_eq!(blobs.size(&hl).unwrap(), None);
    assert_eq!(blobs.get(&hs).unwrap().as_deref(), Some(&scan[..]));

    let h = blobs.put(b"fictional liner notes").unwrap();
    assert_eq!(blobs.get(&h).unwrap().as_deref(), Some(&b"fictional liner notes"[..]));
}

/// `identify`: from the index (no decode), by raw audio key, or by decoding; image rips with a cue sheet beside them,
/// in a ZIP file, or in a `CUESHEET` tag.
#[test]
fn identify() {
    if !have("flac") || !have("metaflac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let tracks = rip(&lib_dir.join("Tracks"), "tracks-flac8-eac");
    let src = t.path().join("src/Image");
    let image = rip(&src, "image-flac0-eac");
    copy_dir(&src, &lib_dir.join("Image"));
    zip_dir(&src, &lib_dir.join("Image.zip"), Some("Image")).unwrap();
    let want = rip_ids(&tracks);
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();
    let d = lib.decodes();

    let one = lib.identify(&FileRef::Path(lib_dir.join("Tracks").join(&tracks.audio[1]))).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!((one[0].pcm_id, one[0].n, one[0].via), (tracks.tracks[1].pcm_id.unwrap(), None, Via::Index));
    let img = lib.identify(&FileRef::Path(lib_dir.join("Image").join(&image.audio[0]))).unwrap();
    assert_eq!(img.iter().map(|t| t.n).collect::<Vec<_>>(), [Some(0), Some(1), Some(2), Some(3)]);
    assert!(img.iter().all(|t| t.via == Via::Index));
    assert_eq!(img.iter().map(|t| t.pcm_id).collect::<BTreeSet<_>>(), want);
    let raw = format!("Image/{}", image.audio[0]).into_bytes();
    let member = lib.identify(&FileRef::ZipMember { zip: lib_dir.join("Image.zip"), raw_name: raw }).unwrap();
    assert_eq!(member, img);
    // A copy outside every library folder: its raw audio bytes are indexed.
    let outside = t.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::copy(lib_dir.join("Tracks").join(&tracks.audio[2]), outside.join("copy.flac")).unwrap();
    metaflac(&["--set-tag=COMMENT=a copy"], &outside.join("copy.flac"));
    let c = lib.identify(&FileRef::Path(outside.join("copy.flac"))).unwrap();
    assert_eq!((c.len(), c[0].pcm_id, c[0].via), (1, tracks.tracks[2].pcm_id.unwrap(), Via::AudioKey));
    assert_eq!(lib.decodes(), d, "nothing decoded so far");
    assert!(lib.identify(&FileRef::Path(lib_dir.join("Tracks").join(tracks.log.as_ref().unwrap()))).is_err());

    // A library that knows nothing decodes: an image with its cue sheet beside it, then with the cue in a tag.
    let t2 = tempfile::tempdir().unwrap();
    let empty = library(store_in(t2.path()), LibraryConfig::default());
    let dec = empty.identify(&FileRef::Path(src.join(&image.audio[0]))).unwrap();
    assert_eq!(empty.decodes(), 1);
    assert!(dec.iter().all(|t| t.via == Via::Decoded));
    assert_eq!(
        dec.iter().map(|t| (t.n, t.pcm_id)).collect::<Vec<_>>(),
        img.iter().map(|t| (t.n, t.pcm_id)).collect::<Vec<_>>()
    );
    let tagged = t.path().join("tagged");
    std::fs::create_dir(&tagged).unwrap();
    std::fs::copy(src.join(&image.audio[0]), tagged.join("image.flac")).unwrap();
    let cue = src.join(image.cue.as_ref().unwrap());
    metaflac(&[&format!("--set-tag-from-file=CUESHEET={}", cue.display())], &tagged.join("image.flac"));
    let dec = empty.identify(&FileRef::Path(tagged.join("image.flac"))).unwrap();
    assert_eq!(
        dec.iter().map(|t| (t.n, t.pcm_id)).collect::<Vec<_>>(),
        img.iter().map(|t| (t.n, t.pcm_id)).collect::<Vec<_>>()
    );
    let alone = empty.identify(&FileRef::Path(src.join(&image.audio[0]).with_file_name("missing.flac")));
    assert!(alone.is_err());
}

/// Candidates: rips (log or cue), store downloads (not CD audio), whether a record of the user holds their tracks.
#[test]
fn candidates() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let tracks = rip(&lib_dir.join("Fictional Artist/Tracks Rip/Disc 1"), "tracks-flac8-eac");
    let src = t.path().join("src/Image Rip");
    rip(&src, "image-flac0-eac");
    zip_dir(&src, &lib_dir.join("Image Rip.zip"), Some("Image Rip")).unwrap();
    let hires = RipSpec {
        format: PcmFormat { rate: 48000, bits: 24, channels: 2 },
        htoa: None,
        log: None,
        cue: false,
        codec: Codec::FlacInternal,
        ..sample_disc()
    };
    szn_fixtures::write_rip(&lib_dir.join("Download"), &hires).unwrap();

    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();
    let lib_dir = szn_sys::path::canonical(&lib_dir).unwrap();
    let mut c = lib.candidates().unwrap();
    c.sort_by(|a, b| a.path.cmp(&b.path));
    let got: Vec<_> = c
        .iter()
        .map(|c| {
            (
                c.path.strip_prefix(&lib_dir).unwrap().to_path_buf(),
                c.zip,
                c.kind,
                c.audio_files,
                c.tracks,
                c.logs,
                c.cues,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("Download".into(), false, CandidateKind::Store, 3, 3, 0, 0),
            ("Fictional Artist/Tracks Rip".into(), false, CandidateKind::Rip, 4, 4, 1, 1),
            ("Image Rip.zip".into(), true, CandidateKind::Rip, 1, 4, 1, 1),
        ]
    );
    assert!(c.iter().all(|c| !c.imported && c.records.is_empty()));

    // The user publishes a record of the disc: both copies of it are imported.
    let me = TestIdentity::new(41);
    store.set_identity(&me.key()).unwrap();
    assert_eq!(store.insert(&me.device_entry(T0)).unwrap(), InsertOutcome::Stored);
    let ids: Vec<PcmId> = rip_ids(&tracks).into_iter().collect();
    let rec = me.sign(T0 + 1, EntryBody::Release(Box::new(test_release("Fictional Album", &ids, None, &[]))));
    assert_eq!(store.insert(&rec).unwrap(), InsertOutcome::Stored);
    let mut c = lib.candidates().unwrap();
    c.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(c.iter().map(|c| c.imported).collect::<Vec<_>>(), [false, true, true]);
    assert_eq!(c[1].records, [id_of(&rec)]);
}

/// A quick scan lists again the folders whose modification time changed and those that hold other folders; the
/// others keep their index, so a file changed in place waits for the next full scan. Quick scans are the phone's
/// (Unix); setting a folder's time through `File::open` does not work on Windows.
#[cfg(unix)]
#[test]
fn quick_scan() {
    use std::fs::{File, FileTimes};
    use std::time::{Duration, SystemTime};
    // A folder's time set apart from the last scan's (a change within the same millisecond would not show).
    let touch = |dir: &Path, secs: u64| {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
        File::open(dir).unwrap().set_times(FileTimes::new().set_modified(t)).unwrap();
    };
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    for a in ["A/One", "A/Two", "B/Three"] {
        std::fs::create_dir_all(lib_dir.join(a)).unwrap();
        std::fs::write(lib_dir.join(a).join("notes.txt"), a).unwrap();
        touch(&lib_dir.join(a), 1);
    }
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();

    // The first quick scan has nothing to go by: everything is listed.
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.indexed, rep.folders_kept), (3, 0), "{rep:?}");

    // Nothing changed: the three album folders are kept, their parents listed.
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.seen, rep.indexed, rep.removed, rep.folders_kept), (0, 0, 0, 3), "{rep:?}");

    // A file added (the folder's time changes), one changed in place (it does not), a folder added.
    std::fs::write(lib_dir.join("A/Two/cover.txt"), "cover").unwrap();
    touch(&lib_dir.join("A/Two"), 2);
    std::fs::write(lib_dir.join("B/Three/notes.txt"), "changed in place").unwrap();
    std::fs::create_dir(lib_dir.join("B/Four")).unwrap();
    std::fs::write(lib_dir.join("B/Four/notes.txt"), "four").unwrap();
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.indexed, rep.removed, rep.folders_kept), (2, 0, 2), "{rep:?}");
    assert!(store.file(root, &rel("A/Two/cover.txt"), None).unwrap().is_some());
    assert!(store.file(root, &rel("B/Four/notes.txt"), None).unwrap().is_some());
    let (_, in_place) = store.file(root, &rel("B/Three/notes.txt"), None).unwrap().unwrap();
    assert_eq!(in_place.size, 7, "kept as it was");

    // A file removed (the folder's time changes, to now) leaves the index on a quick scan. A time put back into the
    // past would read as a folder offline since its files were indexed (DATA-46).
    std::fs::remove_file(lib_dir.join("A/One/notes.txt")).unwrap();
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.indexed, rep.removed, rep.folders_kept), (0, 1, 3), "{rep:?}");

    // A full scan lists everything and finds the change in place; the quick scan after it goes by it.
    let rep = lib.scan(root).unwrap();
    assert_eq!((rep.indexed, rep.removed, rep.folders_kept), (1, 0, 0), "{rep:?}");
    assert_eq!(store.file(root, &rel("B/Three/notes.txt"), None).unwrap().unwrap().1.size, 16);
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.seen, rep.indexed, rep.folders_kept), (0, 0, 4), "{rep:?}");
}

/// A library folder reached through a document provider (the SAF backend, as on Android, over a plain folder here):
/// scanned, decoded and kept current as on the desktop, quick scans included. The SAF backend exists on Unix only.
#[cfg(unix)]
#[test]
fn scan_through_a_document_provider() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use szn_sys::vfs::{self, saf};
    if !have("flac") {
        return;
    }
    static N: AtomicU32 = AtomicU32::new(0);
    let t = tempfile::tempdir().unwrap();
    let real = t.path().join("volume");
    let r = rip(&real.join("Music/Artist/Album"), "tracks-flac8-eac");
    let journals = t.path().join("swaps");
    std::fs::create_dir_all(&journals).unwrap();
    // The folder as the node sees it: a path no real folder is at, reached only through the provider.
    let music = Path::new("/szn-saf-scan")
        .join(format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)))
        .join("Music");
    let problems =
        saf::mount_tree(saf::fake::DirProvider::new("fake", &real), music.clone(), "fake:Music", journals).unwrap();
    assert!(problems.is_empty(), "{problems:?}");

    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&music, true).unwrap();
    let rep = lib.scan(root).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(ids_where(&store, root, |f| f.path.starts_with("Artist")), rip_ids(&r));
    assert_eq!(rep.decoded, r.audio.len() as u64);

    // Unchanged: a quick scan lists the folders above the album and keeps the album.
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.indexed, rep.removed, rep.folders_kept), (0, 0, 1), "{rep:?}");

    // A track deleted by another app: found by a quick scan (the album's time changed) and by a full one.
    std::fs::remove_file(real.join("Music/Artist/Album").join(&r.audio[1])).unwrap();
    let album = std::fs::File::open(real.join("Music/Artist/Album")).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    album.set_times(std::fs::FileTimes::new().set_modified(later)).unwrap();
    let rep = lib.scan_quick(root).unwrap();
    assert_eq!((rep.removed, rep.folders_kept), (1, 0), "{rep:?}");
    assert_eq!(lib.scan(root).unwrap().removed, 0);

    // The grant gone: the folder reads as missing and keeps its index.
    assert!(vfs::unmount(&music));
    vfs::fence(music.parent().unwrap().to_path_buf());
    let rep = lib.scan(root).unwrap();
    assert!(rep.errors.iter().any(|e| e.message.contains("missing")), "{:?}", rep.errors);
    assert_eq!(ids_where(&store, root, |f| f.path.starts_with("Artist")).len(), rip_ids(&r).len() - 1);
}
