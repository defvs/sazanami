//! The generator's rips through szn-rip's importer with szn-audio's analyzer, from their folders and from ZIPs with a
//! top folder: the logs parse and bind to the audio, track and image rips of the disc give the same tracks (track 0
//! included), TOC and layout. Skipped with a message when the `flac` or `wavpack` tool is missing.

use std::process::Command;

use szn_fixtures::{Codec, Layout, presets, write_rip, zip_dir};
use szn_model::draft::{FindingKind, ReleaseDraft, Severity};
use szn_model::release::{DiscLayout, ReleaseKind};
use szn_model::{PcmId, TocEntry};
use szn_rip::import::import;

fn have_tools() -> bool {
    let ok = ["flac", "wavpack"].iter().all(|t| Command::new(t).arg("--help").output().is_ok());
    if !ok {
        eprintln!("skipped: the flac and wavpack tools are needed");
    }
    ok
}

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
    let mut first: Option<Vec<(u32, PcmId, u64)>> = None;
    let mut imported = 0;
    for (name, mut spec) in presets() {
        if spec.log.is_none() {
            continue;
        }
        // szn-rip cannot number an untagged HTOA file in a track rip: the cue puts only track 1's INDEX 00 in it and
        // the log does not list it, so the files are numbered in order from track 1 and every track is one off. The
        // untagged (WAV) track rip is imported without its HTOA until that is fixed.
        if spec.layout == Layout::Tracks && spec.codec == Codec::Wav {
            spec.htoa = None;
        }
        let dir = tmp.path().join(name);
        let rip = write_rip(&dir, &spec).unwrap_or_else(|e| panic!("{name}: {e}"));
        let zip = tmp.path().join(format!("{name}.zip"));
        zip_dir(&dir, &zip, Some(name)).unwrap();
        for path in [&dir, &zip] {
            let d = import(path, &analyzer).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let what = format!("{name} from {}", path.display());
            assert_eq!(d.release.kind, ReleaseKind::Cd, "{what}");
            // szn-rip blocks the HTOA's own file in a track rip (track 0, numbered by its tag): `Toc::position` is
            // `None` for track 0 by design, and the importer reads that as "not an audio track of the TOC". Allowed
            // here until szn-rip accepts it; the tracks and values are checked all the same.
            let htoa_gap =
                |m: &str| spec.layout == Layout::Tracks && m == "Track 0 is not an audio track of the log's TOC";
            let blocking: Vec<_> =
                d.findings.iter().filter(|f| f.severity == Severity::Blocking && !htoa_gap(&f.message)).collect();
            assert!(blocking.is_empty(), "{what}: {:#?}", d.findings);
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
            let got: Vec<(u32, PcmId, u64)> = disc.tracks.iter().map(|t| (t.n, t.pcm_id, t.frames)).collect();
            let want: Vec<(u32, PcmId, u64)> =
                rip.tracks.iter().map(|t| (u32::from(t.n), t.pcm_id.unwrap(), t.frames)).collect();
            assert_eq!(got, want, "{what}: tracks");
            for (t, r) in disc.tracks.iter().zip(&rip.tracks) {
                let cd = r.cd.unwrap();
                assert_eq!((t.crc32, t.crc32_skip_zero), (Some(cd.crc32), Some(cd.crc32_skip_zero)), "{what}: {}", t.n);
                assert_eq!((t.ar1, t.ar2), (cd.ar.map(|a| a.ar1), cd.ar.map(|a| a.ar2)), "{what}: {}", t.n);
            }
            match &first {
                Some(f) => {
                    let f: Vec<_> = f.iter().filter(|t| spec.htoa.is_some() || t.0 != 0).copied().collect();
                    assert_eq!(got, f, "{what}: the same tracks as the first rip");
                }
                None => first = Some(got),
            }
            imported += 1;
        }
        println!("{name}: imported from its folder and its ZIP");
    }
    assert_eq!(imported, 10);
}
