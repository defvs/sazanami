//! Bug hunt (data area, E): the library scan and index, the watcher and the catalog's local releases. Each test fails
//! on dev a0ed1ff and is ignored until its finding is fixed. Needs `flac` (and `wavpack`, `ffmpeg`, `ffprobe` for
//! DATA-13); skips without them.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use szn_audio::Analyzer;
use szn_audio::config::AudioConfig;
use szn_daemon::catalog::{self, pages, query};
use szn_daemon::config::Config;
use szn_daemon::library::{Library, LibraryConfig, Watcher};
use szn_daemon::state::{self, Node, Paths, RootSource};
use szn_store::Shares;

/// A node's data folder base on local disk (SQLite is not used on /workspace).
fn node_base() -> tempfile::TempDir {
    let base = Path::new("/home/dev/.cache/sazanami/hunt-data/e");
    if std::fs::create_dir_all(base).is_ok() {
        tempfile::tempdir_in(base).unwrap()
    } else {
        tempfile::tempdir().unwrap()
    }
}

/// A new node in `dir`, with no network, watcher, mDNS or UPnP.
fn node_in(dir: &Path) -> Arc<Node> {
    let data = dir.join("data");
    state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    std::fs::write(&config, "bootstrap = []\naccuraterip = false\nmdns = false\nupnp = false\nwatch = false\n")
        .unwrap();
    Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap()
}

/// Whether an ffmpeg tool runs (they take `-version`; `have` asks `--version`, which they refuse).
fn have_ff(tool: &str) -> bool {
    let ok = std::process::Command::new(tool).arg("-version").output().is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipped: the `{tool}` tool is missing");
    }
    ok
}

fn tracks(lib: &Library) -> u64 {
    lib.status().unwrap().iter().map(|s| s.tracks).sum()
}

/// DATA-13: a WavPack (or APE, TAK, TTA) file scanned while ffmpeg/ffprobe cannot run was indexed with no tracks,
/// and never read again once the tools were there (the file did not change). It is now left out of the index and
/// read again at the next scan.
#[test]
fn wavpack_scanned_without_ffmpeg_is_read_again_once_it_runs() {
    if !have("wavpack") || !have_ff("ffmpeg") || !have_ff("ffprobe") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let r = rip(&lib_dir.join("Album"), "image-wavpack-xld");
    let store = store_in(t.path());
    let missing = AudioConfig {
        ffmpeg: t.path().join("no-ffmpeg"),
        ffprobe: t.path().join("no-ffprobe"),
        temp_dir: t.path().to_path_buf(),
    };
    let root = {
        let lib = Library::new(store.clone(), Analyzer::new(missing), LibraryConfig::default());
        let root = lib.add(&lib_dir, true).unwrap();
        let rep = lib.scan(root).unwrap();
        eprintln!("without the tools: {} tracks, errors {:?}", rep.tracks, rep.errors);
        assert_eq!(rep.tracks, 0);
        root
    };
    // The user installs ffmpeg and restarts: the same index, the default tools.
    let lib = library(store.clone(), LibraryConfig::default());
    let rep = lib.scan(root).unwrap();
    eprintln!("with the tools: {} tracks, unchanged {}, errors {:?}", rep.tracks, rep.unchanged, rep.errors);
    assert_eq!(ids_where(&store, root, |_| true), rip_ids(&r), "the image is read again once ffmpeg runs");
}

/// DATA-7: a folder inside a publicly shared library folder, added as a library folder shared with nobody, kept
/// being served publicly: the outer folder's rows stayed (with the outer folder's sharing) until the outer folder's
/// next full scan (up to `rescan_minutes`, 60 by default), though SPEC §10 says the deepest folder decides. Now the
/// new folder takes them at once, with no decode, and gives them back when removed.
#[test]
fn unshared_folder_inside_shared_one_is_private_at_once() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let outer = t.path().join("Music");
    let inner = outer.join("Private");
    let r = rip(&inner.join("Album"), "tracks-flac8-eac");
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let outer_id = lib.add(&outer, true).unwrap();
    lib.scan(outer_id).unwrap();
    let ids = rip_ids(&r);
    assert!(ids.iter().all(|p| store.holds_track_in(p, Shares::Public).unwrap()), "shared before");

    // Private as soon as it is added, before any scan.
    let inner_id = lib.add(&inner, false).unwrap();
    assert_eq!(ids_where(&store, inner_id, |_| true), ids, "the inner folder holds the tracks");
    let public: Vec<_> = ids.iter().filter(|p| store.holds_track_in(p, Shares::Public).unwrap()).collect();
    assert!(public.is_empty(), "{} of {} tracks of the unshared folder are still public", public.len(), ids.len());
    assert!(ids_where(&store, outer_id, |_| true).is_empty(), "the outer folder lists them no more");

    // As the watcher does on `library add`: the new folder is scanned, not the outer one; nothing is decoded again.
    let decodes = lib.decodes();
    lib.scan(inner_id).unwrap();
    assert_eq!(ids_where(&store, inner_id, |_| true), ids);
    assert_eq!(lib.decodes(), decodes);

    // Removed: the outer folder holds them again, shared, with no scan.
    lib.remove(inner_id).unwrap();
    assert_eq!(ids_where(&store, outer_id, |_| true), ids, "the outer folder holds them again");
    assert!(ids.iter().all(|p| store.holds_track_in(p, Shares::Public).unwrap()), "shared again");
    let rep = lib.scan(outer_id).unwrap();
    assert_eq!((rep.indexed, rep.removed), (0, 0), "the outer folder's index was right");
    assert_eq!(lib.decodes(), decodes);
}

/// DATA-14: removing a library folder stopped the watching of the library folders inside it (notify's inotify backend
/// removes every watch below the removed path): files copied into the inner folder were not seen until the next full
/// scan.
#[test]
fn removing_outer_folder_keeps_watching_inner_one() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("src");
    let r = rip(&src, "tracks-flac8-eac");
    let outer = t.path().join("Music");
    let inner = outer.join("Sazanami");
    std::fs::create_dir_all(inner.join("Album")).unwrap();
    std::fs::copy(src.join(&r.audio[1]), inner.join("Album/01.flac")).unwrap();
    std::fs::create_dir_all(outer.join("Other")).unwrap();
    std::fs::copy(src.join(&r.audio[2]), outer.join("Other/02.flac")).unwrap();
    let cfg = LibraryConfig {
        rescan_interval: Duration::from_secs(3600),
        watch: true,
        threads: 0,
        debounce: Duration::from_millis(300),
    };
    // A control: a folder beside, not inside, the removed one.
    let beside = t.path().join("Beside");
    std::fs::create_dir_all(&beside).unwrap();
    let lib = library(store_in(t.path()), cfg);
    let outer_id = lib.add(&outer, true).unwrap();
    lib.add(&inner, true).unwrap();
    lib.add(&beside, true).unwrap();
    let w = Watcher::start(lib.clone()).unwrap();
    wait_for(Duration::from_secs(10), || tracks(&lib) == 2).expect("the first scans");

    // Watching works before.
    std::fs::copy(src.join(&r.audio[3]), inner.join("Album/03.flac")).unwrap();
    wait_for(Duration::from_secs(5), || tracks(&lib) == 3).expect("a copy into the inner folder, before");

    lib.remove(outer_id).unwrap();
    wait_for(Duration::from_secs(5), || tracks(&lib) == 2).expect("the outer folder's track leaves");
    // Let the watcher see the change of folders.
    let _ = wait_for(Duration::from_secs(2), || false);
    assert!(lib.status().unwrap().iter().all(|s| s.watch_error.is_none()));

    // The watcher still runs: a copy into the folder beside is seen.
    std::fs::copy(src.join(&r.audio[2]), beside.join("02.flac")).unwrap();
    wait_for(Duration::from_secs(5), || tracks(&lib) == 3).expect("a copy into the folder beside");

    std::fs::copy(src.join(&r.audio[0]), inner.join("Album/00.flac")).unwrap();
    let seen = wait_for(Duration::from_secs(8), || tracks(&lib) == 4);
    drop(w);
    assert!(seen.is_some(), "a file copied into the inner folder after the outer one was removed is not seen");
}

/// DATA-11: the local (unsigned) release of a disc image with a hidden track one audio numbered and named its tracks
/// one off: the HTOA slice took track 1's number and cue title, each track the next one's, and the last was named
/// "<image stem> 4". Each track now has its cue track's number and title.
#[test]
fn local_image_release_with_htoa_is_numbered_as_its_cue() {
    if !have("flac") {
        return;
    }
    let base = node_base();
    let node = node_in(base.path());
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let r = rip(&lib_dir.join("Album"), "image-flac0-eac");
    assert!(r.tracks.iter().any(|t| t.n == 0), "the sample disc has an HTOA");
    let root = node.library.add(&lib_dir, false).unwrap();
    let rep = node.library.scan(root).unwrap();
    assert_eq!(rep.tracks as usize, r.tracks.len(), "{:?}", rep.errors);

    let c = catalog::get(&node).unwrap();
    let q: query::BrowseQuery = serde_json::from_value(json!({ "kind": "releases", "show": "local" })).unwrap();
    let items = query::browse(&node, &c, &q).unwrap()["items"].clone();
    let id = items[0]["id"].as_str().expect("one local release").to_owned();
    let page = pages::release(&node, &c, &id, &pages::ReleaseQuery::default(), None).unwrap();
    let shown: Vec<(u64, String, String)> = page["discs"][0]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t: &Value| {
            (
                t["n"].as_u64().unwrap(),
                t["title"].as_str().unwrap_or("").to_owned(),
                t["pcm_id"].as_str().unwrap().into(),
            )
        })
        .collect();
    eprintln!("shown: {:#?}", shown.iter().map(|(n, t, _)| (n, t)).collect::<Vec<_>>());
    for rt in r.tracks.iter().filter(|t| t.n >= 1) {
        let pcm = rt.pcm_id.unwrap().to_hex();
        let (n, title, _) = shown.iter().find(|s| s.2 == pcm).expect("each track is shown");
        assert_eq!((*n, title.as_str()), (u64::from(rt.n), rt.title.as_str()), "track {} of the cue", rt.n);
    }
}

/// The titles of the local release of the only folder the library shows.
fn local_titles(node: &Arc<Node>) -> Vec<String> {
    let c = catalog::get(node).unwrap();
    let q: query::BrowseQuery = serde_json::from_value(json!({ "kind": "releases", "show": "local" })).unwrap();
    let items = query::browse(node, &c, &q).unwrap()["items"].clone();
    let id = items[0]["id"].as_str().expect("one local release").to_owned();
    let page = pages::release(node, &c, &id, &pages::ReleaseQuery::default(), None).unwrap();
    page["discs"][0]["tracks"].as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap_or("").into()).collect()
}

/// DATA-12: the local release of a disc image kept the titles of its cue sheet as first read: the catalog's tag
/// cache was keyed by the audio file (path, size, time) only, so a cue sheet edited later (a typo fixed) showed its
/// old titles until the daemon restarted or the image itself changed. The cue sheet now keys the cache too.
#[test]
fn local_image_release_shows_edited_cue_titles() {
    if !have("flac") {
        return;
    }
    let base = node_base();
    let node = node_in(base.path());
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let r = rip(&lib_dir.join("Album"), "image-flac0-eac");
    let root = node.library.add(&lib_dir, false).unwrap();
    node.library.scan(root).unwrap();
    let before = local_titles(&node);
    assert!(before.iter().any(|t| t == "Tone"), "{before:?}");

    let cue = r.dir.join(r.cue.as_ref().unwrap());
    let text = std::fs::read_to_string(&cue).unwrap();
    assert!(text.contains("TITLE \"Tone\""));
    std::fs::write(&cue, text.replace("TITLE \"Tone\"", "TITLE \"Tone (Fixed)\"")).unwrap();
    let rep = node.library.scan(root).unwrap();
    assert!(rep.indexed >= 1, "the cue sheet's row changed: {rep:?}");
    let after = local_titles(&node);
    assert!(after.iter().any(|t| t == "Tone (Fixed)"), "the edited cue title is shown: {after:?}");
}

/// DATA-48: a file the listing finds but whose details cannot be read (here: in a folder that can be listed but not
/// entered) lost its index row, so it was decoded again once readable. Its row is now kept, with an error.
#[cfg(unix)]
#[test]
fn file_whose_details_cannot_be_read_keeps_its_row() {
    use std::os::unix::fs::PermissionsExt;
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let album = lib_dir.join("Album");
    let r = rip(&album, "tracks-flac8-eac");
    std::fs::create_dir_all(lib_dir.join("Other")).unwrap();
    std::fs::copy(album.join(&r.audio[0]), lib_dir.join("Other/x.flac")).unwrap();
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();
    let before = store.files(root).unwrap();

    // Listed (read), not entered (no search): each name is found, its details are refused.
    std::fs::set_permissions(&album, std::fs::Permissions::from_mode(0o644)).unwrap();
    let refused = std::fs::metadata(album.join(&r.audio[0])).is_err();
    let rep = lib.scan(root);
    std::fs::set_permissions(&album, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !refused {
        eprintln!("skipped: the file's details can still be read (running as root?)");
        return;
    }
    let rep = rep.unwrap();
    eprintln!("removed {}, errors {:?}", rep.removed, rep.errors);
    assert_eq!(store.files(root).unwrap(), before, "the rows of the files whose details cannot be read are kept");
    // Errors name the library's canonical path (on macOS the temp folder /var is a link to /private/var).
    let album = szn_sys::path::canonical(&album).unwrap();
    assert!(rep.errors.iter().any(|e| e.path.starts_with(&album)), "an error says why");

    let rep = lib.scan(root).unwrap();
    assert_eq!((rep.decoded, rep.indexed), (0, 0), "nothing is read again once the details can be read");
}

/// DATA-46: below a folder of a library folder that lists nothing at all and did not change since its files were
/// indexed (a drive or share mounted there and not mounted now), the index rows were dropped, so every file was
/// decoded again when it came back. They are now kept, with an error; a folder emptied by deleting its files (it
/// changes) still loses them. Unix only: setting a folder's time through `File::open` does not work on Windows.
#[cfg(unix)]
#[test]
fn unmounted_subfolder_keeps_its_rows() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let nas = lib_dir.join("NAS");
    let r = rip(&nas.join("Album"), "tracks-flac8-eac");
    let other = lib_dir.join("Other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(nas.join("Album").join(&r.audio[0]), other.join("x.flac")).unwrap();
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();
    let on_nas = |f: &szn_store::LibraryFile| f.path.starts_with("NAS");
    let held = ids_where(&store, root, on_nas);
    assert_eq!(held, rip_ids(&r));

    // Not mounted: the share's files are gone and the folder it was mounted on is there, empty, as it was before.
    let away = t.path().join("away");
    std::fs::rename(&nas, &away).unwrap();
    std::fs::create_dir(&nas).unwrap();
    let before = std::time::SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::open(&nas).unwrap().set_modified(before).unwrap();
    let rep = lib.scan(root).unwrap();
    eprintln!("not mounted: removed {}, errors {:?}", rep.removed, rep.errors);
    assert_eq!(ids_where(&store, root, on_nas), held, "the rows below the empty folder are kept");
    let canonical_nas = szn_sys::path::canonical(&nas).unwrap();
    assert!(rep.errors.iter().any(|e| e.path == canonical_nas), "an error says why");

    // Mounted again: nothing is decoded.
    std::fs::remove_dir(&nas).unwrap();
    std::fs::rename(&away, &nas).unwrap();
    let rep = lib.scan(root).unwrap();
    assert_eq!(rep.decoded, 0, "{rep:?}");

    // A folder emptied by hand changes: its rows go.
    std::fs::remove_file(other.join("x.flac")).unwrap();
    let rep = lib.scan(root).unwrap();
    assert_eq!(rep.removed, 1, "{:?}", rep.errors);
    assert!(store.files(root).unwrap().iter().all(|(_, f)| !f.path.starts_with("Other")));
}
