//! Rebuilds of the owner's sample releases (SZN_SAMPLES, default /workspace/sazanami/samples), read in place. Skipped
//! with a message when the folder is missing. Run in release mode:
//!
//! `cargo test --release -p szn-audio --test rebuild -- --nocapture`
//!
//! Each sample ZIP is imported here as a draft-like record (tracks, tags snapshot, files as blobs), its tracks served
//! as pieces from the ZIP as the library serves them, then rebuilt: as a ZIP for every release, as a folder for the
//! smaller ones, and with the image layout for one CD. The rebuilt ZIP has the original's member names (top folder
//! and folder entries included); every file that is not audio has the original's bytes; every audio file decodes to
//! its pcm_id and carries the original's tags. Output goes to SZN_REBUILD_OUT (default
//! /workspace/sazanami/scratch/a1/rebuild; give each concurrent run its own) and is deleted after each release; the
//! track cache goes to SZN_REBUILD_CACHE (default: a folder of this run's own in the system temp dir, so that two runs
//! at once do not wipe each other's pieces). SZN_REBUILD_ONLY limits the run to the ZIPs whose name contains it.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use szn_audio::analyzer::read_tags;
use szn_audio::pieces::{FlacPieceDecoder, LibraryPieces};
use szn_audio::rebuild::{Layout, Options, PieceAudioSource, rebuild};
use szn_audio::track::{MemLocator, TrackLocation};
use szn_audio::trackcache::TrackCache;
use szn_audio::{Analyzer, AudioConfig};
use szn_model::mem::MemBlobStore;
use szn_model::{
    AudioAnalyzer, BlobStore, CdDisc, Container, Disc, DiscLayout, FileRef, FileRole, Release, ReleaseFile,
    ReleaseKind, TagsFile, TagsSnapshot, TocEntry, Track, TrackSlice,
};

fn samples_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("SZN_SAMPLES").unwrap_or_else(|_| "/workspace/sazanami/samples".into()));
    if dir.join("cd").is_dir() || dir.join("digital").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipped: no sample folder at {} (set SZN_SAMPLES)", dir.display());
        None
    }
}

/// A sample ZIP's member.
struct Member {
    name: String,
    raw_name: Vec<u8>,
    dir: bool,
}

fn members(zip: &Path) -> Vec<Member> {
    let mut z = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    (0..z.len())
        .map(|i| {
            let f = z.by_index_raw(i).unwrap();
            Member { name: f.name().unwrap().to_string(), raw_name: f.name_raw().to_vec(), dir: f.is_dir() }
        })
        .collect()
}

fn read_member(zip: &Path, raw_name: &[u8]) -> Vec<u8> {
    szn_audio::source::read_with(&FileRef::ZipMember { zip: zip.to_path_buf(), raw_name: raw_name.to_vec() }, |r| {
        let mut out = Vec::new();
        r.read_to_end(&mut out)?;
        Ok(out)
    })
    .unwrap()
}

fn role(path: &str) -> FileRole {
    let lower = path.to_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    match ext {
        "log" => FileRole::Log,
        "cue" => FileRole::Cue,
        "m3u" | "m3u8" => FileRole::Playlist,
        "jpg" | "jpeg" | "png" if lower.contains("cover") || lower.contains("front") => FileRole::Cover,
        "jpg" | "jpeg" | "png" => FileRole::Scan,
        "pdf" => FileRole::Booklet,
        _ => FileRole::Other,
    }
}

/// A draft-like record of a sample ZIP: one disc of FLAC track files, every other file a blob.
fn import(
    zip: &Path,
    cd: bool,
    analyzer: &Analyzer,
    locator: &MemLocator,
    blobs: &MemBlobStore,
) -> (Release, TagsSnapshot, Vec<Member>) {
    let all = members(zip);
    let tops: BTreeSet<&str> = all.iter().map(|m| m.name.split('/').next().unwrap()).collect();
    let root = (tops.len() == 1 && all.iter().all(|m| m.name.contains('/'))).then(|| tops.first().unwrap().to_string());
    let prefix = root.as_ref().map(|r| format!("{r}/")).unwrap_or_default();
    let rel = |m: &Member| m.name[prefix.len()..].to_string();
    let mut audio: Vec<&Member> = all.iter().filter(|m| !m.dir && m.name.to_lowercase().ends_with(".flac")).collect();
    audio.sort_by_key(|m| rel(m));
    let tracks: Mutex<Vec<(Track, TagsFile)>> = Mutex::new(Vec::new());
    let next = Mutex::new(0usize);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().unwrap().get() {
            s.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        *n += 1;
                        *n - 1
                    };
                    let Some(m) = audio.get(i) else { break };
                    let file = FileRef::ZipMember { zip: zip.to_path_buf(), raw_name: m.raw_name.clone() };
                    let whole = TrackSlice { start: 0, end: None, cd: false, ar_position: None };
                    let a = analyzer.analyze(&file, &[whole]).unwrap();
                    let tags = read_tags(analyzer, &file).unwrap();
                    for p in &tags.pictures {
                        blobs.put(p).unwrap();
                    }
                    let f = a.format;
                    locator.insert(a.tracks[0].pcm_id, TrackLocation { file, start: 0, frames: a.frames, format: f });
                    let track = Track {
                        n: i as u32 + 1,
                        pcm_id: a.tracks[0].pcm_id,
                        rate: f.rate,
                        bits: f.bits,
                        channels: f.channels,
                        frames: a.frames,
                        title: None,
                        artist: None,
                        path: Some(rel(m)),
                        orig: Some(a.orig),
                        crc32: None,
                        crc32_skip_zero: None,
                        ar1: None,
                        ar2: None,
                    };
                    tracks.lock().unwrap().push((track, TagsFile { path: Some(rel(m)), ..tags.file }));
                }
            });
        }
    });
    let mut tracks = tracks.into_inner().unwrap();
    tracks.sort_by_key(|t| t.0.n);
    let mut files = Vec::new();
    for m in all.iter().filter(|m| !m.dir && !m.name.to_lowercase().ends_with(".flac")) {
        let data = read_member(zip, &m.raw_name);
        let blob = blobs.put(&data).unwrap();
        files.push(ReleaseFile { path: Some(rel(m)), role: role(&m.name), disc: None, blob, size: data.len() as u64 });
    }
    let snapshot = TagsSnapshot { v: 1, files: tracks.iter().map(|t| t.1.clone()).collect() };
    let tracks: Vec<Track> = tracks.into_iter().map(|t| t.0).collect();
    let disc_cd = cd.then(|| {
        let mut at = 0;
        let mut toc = Vec::new();
        for t in &tracks {
            toc.push(TocEntry { n: t.n as u8, lba: (at / 588) as u32, audio: true });
            at += t.frames;
        }
        let leadout = (at / 588) as u32;
        CdDisc {
            toc,
            leadout,
            layout: DiscLayout::Tracks,
            software: None,
            drive: None,
            read_offset: None,
            gap_mode: None,
        }
    });
    let zip_name = zip.file_name().unwrap().to_str().unwrap().to_string();
    let release = Release {
        kind: if cd { ReleaseKind::Cd } else { ReleaseKind::Digital },
        folder: zip_name.trim_end_matches(".zip").to_string(),
        container: Some(Container { zip: zip_name, root }),
        title: "Sample".into(),
        artist: "Sample Artist".into(),
        title_latin: None,
        artist_latin: None,
        catalog: None,
        event: None,
        label: None,
        date: None,
        ids: None,
        claimed_ripper: None,
        comment: None,
        digital: None,
        discs: vec![Disc { n: 1, cd: disc_cd, tracks }],
        files,
        supersedes: None,
    };
    (release, snapshot, all)
}

/// Checks a rebuilt audio file against the original: pcm_id and tags.
fn check_audio(analyzer: &Analyzer, rebuilt: &FileRef, original: &FileRef, track: &Track) {
    let whole = TrackSlice { start: 0, end: None, cd: false, ar_position: None };
    let a = analyzer.analyze(rebuilt, &[whole]).unwrap();
    assert_eq!(a.tracks[0].pcm_id, track.pcm_id, "{:?}", track.path);
    assert_eq!(read_tags(analyzer, rebuilt).unwrap(), read_tags(analyzer, original).unwrap(), "{:?}", track.path);
}

#[test]
fn sample_rebuilds() {
    let Some(dir) = samples_dir() else { return };
    let only = std::env::var("SZN_REBUILD_ONLY").unwrap_or_default();
    let out_root = PathBuf::from(
        std::env::var("SZN_REBUILD_OUT").unwrap_or_else(|_| "/workspace/sazanami/scratch/a1/rebuild".into()),
    );
    // The track cache on local disk; by default one per run, so that two runs at once do not wipe each other's pieces.
    let cache_root = std::env::var_os("SZN_REBUILD_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("szn-rebuild-cache-{}", std::process::id())));
    let mut zips: Vec<(PathBuf, bool)> = Vec::new();
    for (sub, cd) in [("cd", true), ("digital", false)] {
        for e in std::fs::read_dir(dir.join(sub)).into_iter().flatten() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|e| e == "zip") && p.to_string_lossy().contains(&only) {
                zips.push((p, cd));
            }
        }
    }
    zips.sort();
    assert!(!zips.is_empty());
    let analyzer = Analyzer::new(AudioConfig::default());
    let mut image_done = false;
    let mut totals = (0usize, 0usize, 0u64);
    for (zip, cd) in &zips {
        let name = zip.file_name().unwrap().to_string_lossy().into_owned();
        let t0 = Instant::now();
        let locator = Arc::new(MemLocator::new());
        let blobs = MemBlobStore::new();
        let (mut release, snapshot, originals) = import(zip, *cd, &analyzer, &locator, &blobs);
        let import_secs = t0.elapsed().as_secs_f64();
        let _ = std::fs::remove_dir_all(&cache_root);
        let cache = Arc::new(TrackCache::open(&cache_root, 4 << 30).unwrap());
        let pieces = LibraryPieces::new(analyzer.clone(), locator.clone(), cache);
        let src = PieceAudioSource { pieces: &pieces, decoder: &FlacPieceDecoder, outboards: None };
        let out = out_root.join("out");
        let _ = std::fs::remove_dir_all(&out);
        let tracks: BTreeMap<String, &Track> =
            release.discs[0].tracks.iter().map(|t| (t.path.clone().unwrap(), t)).collect();
        let prefix = release.container.as_ref().unwrap().root.as_ref().map(|r| format!("{r}/")).unwrap_or_default();
        let original =
            |path: &str| FileRef::ZipMember { zip: zip.clone(), raw_name: format!("{prefix}{path}").into_bytes() };

        // As a ZIP.
        let t1 = Instant::now();
        let zip_opts = Options { zip: true, ..Options::default() };
        let r = rebuild(&analyzer, &release, Some(&snapshot), &src, &blobs, &out, &zip_opts).unwrap();
        let zip_secs = t1.elapsed().as_secs_f64();
        assert!(r.missing.is_empty() && r.notes.is_empty(), "{name}: {:?} {:?}", r.missing, r.notes);
        let size = std::fs::metadata(&r.path).unwrap().len();
        assert_eq!(r.path.file_name().unwrap().to_string_lossy(), name);
        let rebuilt = members(&r.path);
        let want: BTreeSet<&str> = originals.iter().map(|m| m.name.as_str()).collect();
        let got: BTreeSet<&str> = rebuilt.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(got, want, "{name}: member names");
        for m in rebuilt.iter().filter(|m| !m.dir) {
            let path = &m.name[prefix.len()..];
            let file = FileRef::ZipMember { zip: r.path.clone(), raw_name: m.raw_name.clone() };
            match tracks.get(path) {
                Some(t) => check_audio(&analyzer, &file, &original(path), t),
                None => assert!(
                    read_member(&r.path, &m.raw_name) == read_member(zip, format!("{prefix}{path}").as_bytes()),
                    "{name}: {path}"
                ),
            }
        }
        totals.0 += 1;
        totals.1 += r.written.len();
        totals.2 += size;
        println!(
            "{name}: imported in {import_secs:.1} s; ZIP of {} files ({} tracks, {:.0} MiB, original {:.0} MiB) \
             rebuilt in {zip_secs:.1} s",
            r.written.len(),
            tracks.len(),
            size as f64 / f64::from(1 << 20),
            std::fs::metadata(zip).unwrap().len() as f64 / f64::from(1 << 20),
        );
        std::fs::remove_dir_all(&out).unwrap();

        // As a folder (the default, also for a release from a ZIP), for the smaller releases.
        if std::fs::metadata(zip).unwrap().len() < 200 << 20 {
            let t2 = Instant::now();
            let r = rebuild(&analyzer, &release, Some(&snapshot), &src, &blobs, &out, &Options::default()).unwrap();
            assert_eq!(r.path, out.join(&release.folder));
            let mut found = Vec::new();
            let mut stack = vec![r.path.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(d).unwrap() {
                    let p = e.unwrap().path();
                    if p.is_dir() {
                        stack.push(p);
                    } else {
                        found.push(p.strip_prefix(&r.path).unwrap().to_str().unwrap().to_string());
                    }
                }
            }
            found.sort();
            let mut want: Vec<String> =
                originals.iter().filter(|m| !m.dir).map(|m| m.name[prefix.len()..].to_string()).collect();
            want.sort();
            assert_eq!(found, want, "{name}: folder");
            for path in &found {
                let file = FileRef::Path(r.path.join(path));
                match tracks.get(path.as_str()) {
                    Some(t) => check_audio(&analyzer, &file, &original(path), t),
                    None => assert!(
                        std::fs::read(r.path.join(path)).unwrap()
                            == read_member(zip, format!("{prefix}{path}").as_bytes())
                    ),
                }
            }
            println!("  folder of {} files rebuilt in {:.1} s", found.len(), t2.elapsed().as_secs_f64());
            std::fs::remove_dir_all(&out).unwrap();
        }

        // The image layout, for one CD.
        if *cd && !image_done {
            image_done = true;
            release.container = None;
            let opts = Options { layout: Layout::Image, ..Options::default() };
            let t3 = Instant::now();
            let r = rebuild(&analyzer, &release, Some(&snapshot), &src, &blobs, &out, &opts).unwrap();
            let image = r.written.iter().find(|p| p.ends_with(".flac")).unwrap();
            let cue = std::fs::read_to_string(out.join(image.replace(".flac", ".cue"))).unwrap();
            assert_eq!(cue.matches("INDEX 01").count(), tracks.len());
            let n_flac = r.written.iter().filter(|p| p.ends_with(".flac")).count();
            assert_eq!(n_flac, 1, "{:?}", r.written);
            let slices: Vec<TrackSlice> = {
                let mut at = 0;
                release.discs[0]
                    .tracks
                    .iter()
                    .map(|t| {
                        at += t.frames;
                        TrackSlice { start: at - t.frames, end: Some(at), cd: false, ar_position: None }
                    })
                    .collect()
            };
            let a = analyzer.analyze(&FileRef::Path(out.join(image)), &slices).unwrap();
            let ids: Vec<_> = a.tracks.iter().map(|t| t.pcm_id).collect();
            assert_eq!(ids, release.discs[0].tracks.iter().map(|t| t.pcm_id).collect::<Vec<_>>());
            println!(
                "  image layout: {image} and its cue rebuilt in {:.1} s; notes: {:?}",
                t3.elapsed().as_secs_f64(),
                r.notes
            );
            std::fs::remove_dir_all(&out).unwrap();
        }
        let _ = std::fs::remove_dir_all(&cache_root);
    }
    println!(
        "{} releases rebuilt: {} files, {:.2} GiB of ZIPs",
        totals.0,
        totals.1,
        totals.2 as f64 / f64::from(1u32 << 30)
    );
}
