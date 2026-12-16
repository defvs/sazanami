//! The owner's sample rips, read in place (never copied into the repository): their EAC logs and cue sheets. Skips
//! with a message when the samples are missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeSet;

use szn_rip::cue::{CueSheet, match_file};
use szn_rip::log::score;
use szn_rip::log::{self, ArStatus, Ripper};
use szn_rip::toc::Toc;

#[test]
fn owner_eac_logs() {
    let Some(samples) = common::samples() else { return };
    let zips = common::sample_zips(&samples, "cd");
    assert_eq!(zips.len(), 7);
    let (mut logs, mut copy_crcs, mut ar2, mut tocs) = (0, 0, 0, BTreeSet::new());
    for z in &zips {
        let members = common::zip_members(z, ".log");
        assert_eq!(members.len(), 1, "{}", z.display());
        for (name, bytes) in members {
            let l = log::parse(&bytes);
            logs += 1;
            assert_eq!((l.ripper, l.decoded.encoding, l.language), (Some(Ripper::Eac), "UTF-16LE", "en"), "{name}");
            assert!(l.has_checksum() && !l.combined(), "{name}");
            let s = &l.sessions[0];
            assert_eq!(s.settings.null_samples, Some(true), "{name}");
            assert!(s.settings.gaps_appended_to_previous(), "{name}: {:?}", s.settings.gap_handling);
            assert!(!s.range, "{name}");
            assert_eq!(s.tracks.len(), s.toc.len(), "{name}");
            for t in &s.tracks {
                assert!(t.copy_crc.is_some() && t.copy_ok, "{name} {:?}", t.n);
                copy_crcs += 1;
                for r in &t.ar {
                    if r.version == Some(2) && r.crc.is_some() && matches!(r.status, ArStatus::Accurate { .. }) {
                        ar2 += 1;
                    }
                }
            }
            let toc = Toc::from_rows(&s.toc, &[]).unwrap();
            assert!(toc.entries.iter().all(|e| e.audio), "{name}");
            assert!(tocs.insert(toc.toc_id()), "{name}: a second disc with the same toc_id");
            let sc = score::score(&l);
            eprintln!("{name}: score {:?}, {} deductions", sc.score, sc.deductions.len());
        }
    }
    assert_eq!((logs, copy_crcs, ar2, tocs.len()), (7, 77, 34, 7));
}

#[test]
fn owner_cues_map_to_flac_tracks() {
    let Some(samples) = common::samples() else { return };
    let mut mapped = 0;
    for z in common::sample_zips(&samples, "cd") {
        let flacs = common::zip_names(&z, ".flac");
        let names: Vec<&str> = flacs.iter().map(|n| n.rsplit('/').next().unwrap()).collect();
        let (name, bytes) = common::zip_members(&z, ".cue").pop().unwrap();
        let cue = CueSheet::parse(&bytes);
        assert!(cue.problems.is_empty(), "{name}: {:?}", cue.problems);
        assert_eq!(cue.files.len(), names.len(), "{name}");
        assert!(cue.files.iter().all(|f| f.name.ends_with(".wav")), "{name}");
        assert!(!cue.is_image());
        let mut seen = BTreeSet::new();
        for (n, f) in cue.track_files() {
            let i = match_file(&cue.files[f].name, &names).unwrap_or_else(|| panic!("{name}: {}", cue.files[f].name));
            assert!(names[i].starts_with(&format!("{n:02}")), "{name}: track {n} -> {}", names[i]);
            assert!(seen.insert(i));
            mapped += 1;
        }
    }
    assert_eq!(mapped, 77);
}
