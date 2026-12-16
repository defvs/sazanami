//! The generator's rips through szn-rip's importer with szn-audio's analyzer, from their folders and from ZIPs with a
//! top folder: the logs parse and bind to the audio, track and image rips of the disc give the same tracks (track 0,
//! the hidden track one audio, included), TOC and layout. Skipped with a message when the `flac` or `wavpack` tool is
//! missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::process::Command;

use szn_fixtures::{Layout, presets, write_rip, zip_dir};
use szn_model::draft::{BlobSource, FindingKind, ReleaseDraft, ReviewFinding, Severity};
use szn_model::release::{DiscLayout, FileRole, ReleaseKind, TagsSnapshot};
use szn_model::{PcmId, TocEntry};
use szn_rip::import::import;

fn have_tools() -> bool {
    let ok = ["flac", "wavpack"].iter().all(|t| Command::new(t).arg("--help").output().is_ok());
    if !ok {
        eprintln!("skipped: the flac and wavpack tools are needed");
    }
    ok
}

/// A disc's tracks: number, `pcm_id`, frames.
type Tracks = Vec<(u32, PcmId, u64)>;

fn has(d: &ReleaseDraft, kind: FindingKind, severity: Severity, text: &str) -> bool {
    d.findings.iter().any(|f| f.kind == kind && f.severity == severity && f.message.contains(text))
}

#[test]
fn imported_rips() {
    if !have_tools() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let analyzer = szn_audio::Analyzer::new(szn_audio::AudioConfig {
        temp_dir: tmp.path().to_path_buf(),
        ..szn_audio::AudioConfig::default()
    });
    let mut all: Vec<(String, Layout, Tracks)> = Vec::new();
    for (name, spec) in presets() {
        if spec.log.is_none() {
            continue;
        }
        assert!(spec.htoa.is_some(), "{name}: the presets with a log have a hidden track one audio");
        let dir = tmp.path().join(name);
        let rip = write_rip(&dir, &spec).unwrap_or_else(|e| panic!("{name}: {e}"));
        let zip = tmp.path().join(format!("{name}.zip"));
        zip_dir(&dir, &zip, Some(name)).unwrap();
        for path in [&dir, &zip] {
            let d = import(path, &analyzer).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let what = format!("{name} from {}", path.display());
            assert_eq!(d.release.kind, ReleaseKind::Cd, "{what}");
            assert!(!d.blocked(), "{what}: {:#?}", d.findings);
            let warned = |f: &ReviewFinding| f.kind == FindingKind::LogMismatch && f.severity == Severity::Warning;
            assert!(!d.findings.iter().any(warned), "{what}: {:#?}", d.findings);
            assert!(
                has(&d, FindingKind::LogMismatch, Severity::Info, "The log matches the audio"),
                "{what}: {:#?}",
                d.findings
            );
            assert_eq!(d.release.discs.len(), 1, "{what}");
            let disc = &d.release.discs[0];
            let cd = disc.cd.as_ref().unwrap_or_else(|| panic!("{what}: no CD disc"));
            let layout = match spec.layout {
                Layout::Tracks => DiscLayout::Tracks,
                Layout::Image => DiscLayout::Image,
            };
            assert_eq!(cd.layout, layout, "{what}");
            let toc: Vec<TocEntry> = cd.toc.clone();
            assert_eq!((toc, Some(cd.leadout)), (rip.toc.clone(), rip.leadout), "{what}: TOC");
            let got: Tracks = disc.tracks.iter().map(|t| (t.n, t.pcm_id, t.frames)).collect();
            let want: Tracks = rip.tracks.iter().map(|t| (u32::from(t.n), t.pcm_id.unwrap(), t.frames)).collect();
            assert_eq!(got, want, "{what}: tracks");
            for (t, r) in disc.tracks.iter().zip(&rip.tracks) {
                let cd = r.cd.unwrap();
                assert_eq!((t.crc32, t.crc32_skip_zero), (Some(cd.crc32), Some(cd.crc32_skip_zero)), "{what}: {}", t.n);
                assert_eq!((t.ar1, t.ar2), (cd.ar.map(|a| a.ar1), cd.ar.map(|a| a.ar2)), "{what}: {}", t.n);
            }
            assert_eq!(got[0].0, 0, "{what}: track 0 first");
            // The tags snapshot blob is szn-model's encoding of the draft's snapshot and round-trips through it.
            let tags = d.tags.as_ref().unwrap();
            let file = d.release.files.iter().find(|f| f.role == FileRole::Tags).unwrap();
            let blob = d.blobs.iter().find(|b| b.hash == file.blob).unwrap();
            let BlobSource::Made(bytes) = &blob.source else { panic!("{what}: {:?}", blob.source) };
            assert_eq!(*bytes, tags.to_cbor(), "{what}");
            assert_eq!(TagsSnapshot::from_cbor(bytes).as_ref(), Ok(tags), "{what}");
            all.push((what, spec.layout, got));
        }
        println!("{name}: imported from its folder and its ZIP");
    }
    assert_eq!(all.len(), 10);
    // Every rip gives the image rip's tracks, track 0 (the HTOA's own file in track rips) included.
    let image = &all.iter().find(|r| r.1 == Layout::Image).unwrap().2;
    for (what, _, got) in &all {
        assert_eq!(got[0].1, image[0].1, "{what}: track 0's pcm_id is the image rip's");
        assert_eq!(got, image, "{what}: the image rip's tracks");
    }
}
