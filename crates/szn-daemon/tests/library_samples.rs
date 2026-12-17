//! The library on the owner's sample rips (/workspace/sazanami/samples, read in place, never named here): a CD ZIP
//! with deflated FLAC members and a log, a 24-bit digital ZIP, and an unpacked copy of the CD ZIP, copied into the
//! scratch folder. Skips with a message when the samples are missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Instant;

use common::*;
use szn_daemon::library::{CandidateKind, LibraryConfig};
use szn_model::{AudioAnalyzer, FileRef, PcmId};
use szn_rip::zipname::{RawName, decode_names};

const SAMPLES: &str = "/workspace/sazanami/samples";
const SCRATCH: &str = "/workspace/sazanami/scratch/b-library/samples-lib";

/// A ZIP's members: raw name, decoded path (`None` for folders and names left out), compression.
fn members(zip: &Path) -> Vec<(Vec<u8>, Option<String>, bool)> {
    let mut za = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    let mut raw = Vec::new();
    for i in 0..za.len() {
        let f = za.by_index_raw(i).unwrap();
        raw.push((f.name_raw().to_vec(), f.flags().as_u16() & 0x800 != 0, f.is_dir(), f.compression()));
    }
    let names = decode_names(&raw.iter().map(|(r, u, _, _)| RawName { raw: r, utf8: *u }).collect::<Vec<_>>());
    raw.into_iter()
        .zip(names.names)
        .map(|((r, _, dir, c), n)| {
            let name = n.ok().filter(|m| {
                !dir && !m.dir && m.components[0] != "__MACOSX" && !m.components.iter().any(|c| c.starts_with('.'))
            });
            (r, name.map(|m| m.path()), c == zip::CompressionMethod::Deflated)
        })
        .collect()
}

fn is_flac(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".flac")
}

fn zips(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(Path::new(SAMPLES).join(dir))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "zip")).collect())
        .unwrap_or_default();
    v.sort_by_key(|p| std::fs::metadata(p).map_or(u64::MAX, |m| m.len()));
    v
}

/// Copies `src` to `dst` unless a copy of the same size is there.
fn copy_once(src: &Path, dst: &Path) {
    if std::fs::metadata(dst).is_ok_and(|m| m.len() == std::fs::metadata(src).unwrap().len()) {
        return;
    }
    std::fs::copy(src, dst).unwrap();
}

/// Unpacks a ZIP into `dst` (decoded names), once.
fn unpack_once(zip: &Path, dst: &Path) {
    let done = dst.join(".unpacked");
    let size = std::fs::metadata(zip).unwrap().len().to_string();
    if std::fs::read_to_string(&done).is_ok_and(|s| s == size) {
        return;
    }
    let _ = std::fs::remove_dir_all(dst);
    let list = members(zip);
    let mut za = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    for (i, (_, name, _)) in list.iter().enumerate() {
        let Some(name) = name else { continue };
        let out = dst.join(name);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::io::copy(&mut za.by_index(i).unwrap(), &mut File::create(&out).unwrap()).unwrap();
    }
    std::fs::write(done, size).unwrap();
}

#[test]
fn sample_library() {
    if !Path::new(SAMPLES).is_dir() {
        eprintln!("skipped: {SAMPLES} is missing");
        return;
    }
    // By property: the smallest CD ZIP with deflated FLAC members and a log; the smallest 24-bit digital ZIP.
    let cd = zips("cd").into_iter().find(|z| {
        let m = members(z);
        m.iter().any(|(_, n, d)| *d && n.as_deref().is_some_and(is_flac))
            && m.iter().any(|(_, n, _)| n.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with(".log")))
    });
    let analyzer = szn_audio::Analyzer::default();
    let digital = zips("digital").into_iter().find(|z| {
        let Some((raw, _, _)) = members(z).into_iter().find(|(_, n, _)| n.as_deref().is_some_and(is_flac)) else {
            return false;
        };
        let probe = analyzer.probe(&FileRef::ZipMember { zip: z.clone(), raw_name: raw }).unwrap();
        probe.format.is_ok_and(|f| f.bits == 24)
    });
    let (Some(cd), Some(digital)) = (cd, digital) else {
        eprintln!("skipped: no CD ZIP with deflated FLAC members and a log, or no 24-bit digital ZIP");
        return;
    };
    let lib_dir = PathBuf::from(SCRATCH);
    std::fs::create_dir_all(&lib_dir).unwrap();
    copy_once(&cd, &lib_dir.join("cd.zip"));
    copy_once(&digital, &lib_dir.join("digital.zip"));
    unpack_once(&cd, &lib_dir.join("unpacked"));

    let db = tempfile::tempdir().unwrap();
    let store = store_in(db.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, false).unwrap();
    let t = Instant::now();
    let first = lib.scan(root).unwrap();
    let t1 = t.elapsed();
    assert!(first.errors.is_empty(), "{:?}", first.errors);

    // Counts against the ZIP listings.
    let files = store.files(root).unwrap();
    for (zip, name) in [(&cd, "cd.zip"), (&digital, "digital.zip")] {
        let listed: Vec<String> = members(zip).into_iter().filter_map(|(_, n, _)| n).collect();
        let flacs = listed.iter().filter(|n| is_flac(n)).count() as u64;
        let rows: Vec<_> = files.iter().filter(|(_, f)| f.path == Path::new(name) && f.member.is_some()).collect();
        assert_eq!(rows.len(), listed.len(), "{name}: members");
        let with_tracks: Vec<u64> =
            rows.iter().map(|(id, _)| store.tracks(*id).unwrap().len() as u64).filter(|&n| n > 0).collect();
        assert_eq!(with_tracks.len() as u64, flacs, "{name}: audio members");
        if flacs > 1 {
            assert_eq!(with_tracks.iter().sum::<u64>(), flacs, "{name}: one track per file");
        }
        eprintln!("{name}: {} members, {flacs} FLAC, {} tracks", listed.len(), with_tracks.iter().sum::<u64>());
    }
    // The unpacked copy: the same files and tracks as the CD ZIP.
    let mut pairs = 0;
    for (id, f) in files.iter().filter(|(_, f)| f.path == Path::new("cd.zip") && f.member.is_some()) {
        let name = f.name.as_ref().unwrap();
        let (pid, _) = row(&store, root, &format!("unpacked/{name}"));
        assert_eq!(ids_of(&store, *id), ids_of(&store, pid), "{name}");
        pairs += 1;
    }
    let zip_ids: BTreeSet<PcmId> = ids_where(&store, root, |f| f.path == Path::new("cd.zip"));
    let dir_ids: BTreeSet<PcmId> = ids_where(&store, root, |f| f.path.starts_with("unpacked"));
    assert!(!zip_ids.is_empty());
    assert_eq!(zip_ids, dir_ids);

    // A second scan reads nothing and decodes nothing.
    let decodes = lib.decodes();
    let t = Instant::now();
    let second = lib.scan(root).unwrap();
    let t2 = t.elapsed();
    assert_eq!(lib.decodes(), decodes);
    assert_eq!((second.decoded, second.files_read, second.zips_read, second.indexed), (0, 0, 0, 0));
    assert_eq!(second.unchanged, first.seen);
    assert!(t2 * 20 < t1, "rescan {t2:?} against {t1:?}");
    eprintln!(
        "first scan: {t1:?}, {} files, {} decoded, {} by raw audio key, {} hashed, {} tracks, {} files read, {} ZIPs \
         listed; second scan: {t2:?}, {} unchanged, {} files read, {} decoded; {pairs} ZIP members matched",
        first.seen,
        first.decoded,
        first.reused,
        first.hashed,
        first.tracks,
        first.files_read,
        first.zips_read,
        second.unchanged,
        second.files_read,
        second.decoded,
    );

    // Candidates: the two ZIP files and the unpacked folder, none imported.
    let c = lib.candidates().unwrap();
    assert_eq!(c.len(), 3, "{c:?}");
    assert!(c.iter().all(|c| !c.imported));
    let kind = |p: &str| {
        c.iter().find(|c| c.path.strip_prefix(&lib.status().unwrap()[0].path).unwrap().starts_with(p)).unwrap().kind
    };
    assert_eq!(kind("cd.zip"), CandidateKind::Rip);
    assert_eq!(kind("unpacked"), CandidateKind::Rip);
    assert_eq!(kind("digital.zip"), CandidateKind::Store);
}
