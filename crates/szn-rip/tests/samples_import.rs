//! The importer on the owner's sample ZIPs, read in place with the real analyzer. Skips with a message when the
//! samples are missing. A debug build checks only the smallest ZIP of each kind (decoding 9 GB unoptimised takes
//! minutes); run in release mode for all eleven:
//!
//! `cargo test --release -p szn-rip --test samples_import -- --nocapture`
//!
//! For every ZIP: the kind (`cd` for `cd/`, `digital` for `digital/`), the folder and container, every member found
//! as a track or a file with a role, the scene name's fields, tracks numbered, the log bound to the audio, and the
//! review highlights (none on the ripper's plain paths in the EAC logs or on Bandcamp's URL comment).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use szn_audio::{Analyzer, AudioConfig};
use szn_model::draft::{FindingKind, ReleaseDraft, Severity};
use szn_model::map_name;
use szn_model::release::{DiscLayout, FileRole, ReleaseKind};
use szn_rip::classify::scene_name;
use szn_rip::import::import;

/// The ZIP's non-folder member names, as UTF-8 (every sample name is valid UTF-8).
fn members(zip: &Path) -> Vec<String> {
    let mut a = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    (0..a.len())
        .filter_map(|i| {
            let f = a.by_index_raw(i).unwrap();
            (!f.is_dir()).then(|| String::from_utf8(f.name_raw().to_vec()).unwrap())
        })
        .collect()
}

fn check(zip: &Path, d: &ReleaseDraft, cd: bool) -> String {
    let name = zip.file_name().unwrap().to_str().unwrap();
    let stem = name.strip_suffix(".zip").unwrap();
    let r = &d.release;
    let what =
        |f: &szn_model::draft::ReviewFinding| format!("{:?} {:?} {:?}: {}", f.severity, f.kind, f.file, f.message);
    let problems: Vec<String> = d.findings.iter().filter(|f| f.severity >= Severity::Warning).map(what).collect();
    assert!(problems.is_empty(), "{name}: {problems:#?}");
    assert_eq!(r.kind, if cd { ReleaseKind::Cd } else { ReleaseKind::Digital }, "{name}");
    assert_eq!(r.folder, map_name(stem), "{name}");

    // The container, and every member found as a track or a file.
    let names = members(zip);
    let top = names[0].split('/').next().unwrap().to_owned();
    let root = (cd).then(|| map_name(&top));
    let c = r.container.as_ref().unwrap();
    assert_eq!((c.zip.as_str(), c.root.clone()), (map_name(name).as_str(), root.clone()), "{name}");
    let skip = usize::from(cd);
    let want: BTreeSet<String> =
        names.iter().map(|n| n.split('/').skip(skip).map(map_name).collect::<Vec<_>>().join("/")).collect();
    let mut have: BTreeSet<String> = BTreeSet::new();
    for t in r.discs.iter().flat_map(|d| &d.tracks) {
        have.insert(t.path.clone().unwrap());
    }
    for f in &r.files {
        if let Some(p) = &f.path {
            assert!(have.insert(p.clone()), "{name}: {p} twice");
        } else {
            assert!(f.role.pathless(), "{name}");
        }
    }
    assert_eq!(have, want, "{name}");
    let roles: BTreeSet<&str> = r.files.iter().map(|f| f.role.name()).collect();
    assert!(roles.contains("cover") && roles.contains("tags") && roles.contains("thumb"), "{name}: {roles:?}");
    if cd {
        for role in ["log", "cue", "playlist", "scan"] {
            assert!(roles.contains(role), "{name}: {roles:?}");
        }
    }

    // The scene name.
    if cd {
        let s = scene_name(stem).unwrap();
        assert_eq!((r.date.as_deref(), r.catalog.as_deref()), (Some(s.date.as_str()), Some(s.catalog.as_str())));
        assert_eq!(r.title_latin.as_deref().unwrap_or(&r.title), s.title, "{name}");
        assert_eq!(r.artist_latin.as_deref().unwrap_or(&r.artist), s.circle, "{name}");
    }

    // Tracks numbered; CD tracks are the TOC's audio tracks, bound to the log.
    for disc in &r.discs {
        let ns: Vec<u32> = disc.tracks.iter().map(|t| t.n).collect();
        match &disc.cd {
            Some(c) => {
                assert_eq!(c.layout, DiscLayout::Tracks, "{name}");
                let audio: Vec<u32> = c.toc.iter().filter(|e| e.audio).map(|e| u32::from(e.n)).collect();
                assert_eq!(ns, audio, "{name}");
                assert!(disc.tracks.iter().all(|t| t.crc32.is_some() && t.ar2.is_some()), "{name}");
            }
            None => assert_eq!(ns, (1..=ns.len() as u32).collect::<Vec<_>>(), "{name}"),
        }
    }
    assert_eq!(d.tracks.len(), r.discs.iter().map(|d| d.tracks.len()).sum::<usize>(), "{name}");

    // Review highlights: the ripper's plain paths in the logs (`X:\…`) and the Bandcamp URL comment are not personal.
    let logs: Vec<&str> =
        r.files.iter().filter(|f| f.role == FileRole::Log).filter_map(|f| f.path.as_deref()).collect();
    for l in &logs {
        let on = |kind: FindingKind, text: &str| {
            d.findings.iter().any(|f| f.kind == kind && f.file.as_deref() == Some(*l) && f.message.contains(text))
        };
        assert!(on(FindingKind::LogMismatch, "The log matches the audio"), "{name}: {l}");
        let personal: Vec<&str> = d
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Highlight && f.file.as_deref() == Some(*l))
            .map(|f| f.message.as_str())
            .collect();
        assert!(personal.iter().all(|m| !m.contains(":\\")), "{name}: a path highlighted in {l}: {personal:?}");
    }
    if !cd {
        let dg = r.digital.as_ref().unwrap();
        let url = dg.url.as_deref().unwrap();
        assert!(url.starts_with("https://") && url.contains(".bandcamp.com"), "{name}: {url}");
        assert!(
            !d.findings.iter().any(|f| f.severity == Severity::Highlight && f.message.contains(url)),
            "{name}: the Bandcamp URL comment is highlighted"
        );
    }
    assert!(!d.blocked(), "{name}");
    let count = |k: FindingKind| d.findings.iter().filter(|f| f.kind == k).count();
    let score = d.findings.iter().find(|f| f.message.starts_with("Log score")).map(|f| f.message.clone());
    format!(
        "{:?} discs {} tracks {} files {} findings {} (user names {}, e-mail addresses {}, renamed {}) {}",
        r.kind,
        r.discs.len(),
        d.tracks.len(),
        r.files.len(),
        d.findings.len(),
        count(FindingKind::PersonalUserName),
        count(FindingKind::PersonalEmail),
        count(FindingKind::NameMapped),
        score.unwrap_or_default(),
    )
}

#[test]
fn owner_sample_zips() {
    let Some(samples) = common::samples() else { return };
    let mut jobs: Vec<(PathBuf, bool)> = common::sample_zips(&samples, "cd").into_iter().map(|z| (z, true)).collect();
    jobs.extend(common::sample_zips(&samples, "digital").into_iter().map(|z| (z, false)));
    assert_eq!(jobs.len(), 11);
    let all = jobs.len();
    if cfg!(debug_assertions) {
        let smallest = |cd: bool| {
            jobs.iter().filter(|j| j.1 == cd).min_by_key(|j| std::fs::metadata(&j.0).unwrap().len()).cloned().unwrap()
        };
        jobs = vec![smallest(true), smallest(false)];
        eprintln!("debug build: checking the smallest ZIP of each kind only; run with --release for all {all}");
    }
    let count = jobs.len();
    let tmp = tempfile::tempdir().unwrap();
    let analyzer = Analyzer::new(AudioConfig { temp_dir: tmp.path().to_path_buf(), ..AudioConfig::default() });
    let queue = Mutex::new(jobs);
    let done = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(count);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some((zip, cd)) = queue.lock().unwrap().pop() else { break };
                    let t = Instant::now();
                    let d = import(&zip, &analyzer).unwrap();
                    let line = check(&zip, &d, cd);
                    let name = zip.file_name().unwrap().to_string_lossy().into_owned();
                    eprintln!("{name}: {line} ({:.1} s)", t.elapsed().as_secs_f64());
                    done.lock().unwrap().push(name);
                }
            });
        }
    });
    assert_eq!(done.into_inner().unwrap().len(), count);
}
