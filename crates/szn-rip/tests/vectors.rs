//! The golden vectors `toc.json` and `cd.json` (SPEC Appendix A) through szn-rip's own code: TOCs from synthetic
//! logs, and the binding of synthetic EAC and XLD logs to the vector's CD values.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::{LogTrack, eac_log, rows, xld_log};
use szn_model::audio::{AccurateRip, CdTrackPosition, CdValues};
use szn_rip::bind::{Value, bind};
use szn_rip::cue::CueSheet;
use szn_rip::log::{self, Ripper, TocRow};
use szn_rip::toc::Toc;
use szn_vectors::{array, bytes, hash, load, text, uint};

fn toc_rows(s: &log::Session) -> Vec<TocRow> {
    s.toc.clone()
}

#[test]
fn toc_vectors_from_synthetic_logs() {
    let v = load("toc.json");
    let cases = array(&v["cases"]);
    assert_eq!(cases.len(), 4);
    for case in cases {
        let name = text(&case["name"]);
        let entries: Vec<(u32, u32, bool)> = array(&case["toc"])
            .iter()
            .map(|e| (uint(&e["n"]) as u32, uint(&e["lba"]) as u32, e["audio"].as_bool().unwrap()))
            .collect();
        let leadout = uint(&case["leadout"]) as u32;
        let r = rows(&entries, leadout);
        let tracks: Vec<LogTrack> = entries
            .iter()
            .filter(|e| e.2)
            .map(|e| LogTrack { n: e.0, crc: 0x1234_5678, ..LogTrack::default() })
            .collect();
        // A data track first is not visible in a TOC table: the rip's cue sheet says it.
        let cue: String = entries
            .iter()
            .map(|e| {
                format!(
                    "FILE \"t{0}.wav\" WAVE\n  TRACK {0:02} {1}\n    INDEX 01 00:00:00\n",
                    e.0,
                    if e.2 { "AUDIO" } else { "MODE1/2352" }
                )
            })
            .collect();
        let cue = CueSheet::parse(cue.as_bytes());
        for (ripper, bytes_) in [(Ripper::Eac, eac_log(&r, &tracks, true, None)), (Ripper::Xld, xld_log(&r, &tracks))] {
            let l = log::parse(&bytes_);
            assert_eq!(l.ripper, Some(ripper), "{name}");
            let s = &l.sessions[0];
            let toc = Toc::from_rows(&toc_rows(s), &cue.data_tracks()).unwrap();
            let got: Vec<(u32, u32, bool)> = toc.entries.iter().map(|e| (u32::from(e.n), e.lba, e.audio)).collect();
            assert_eq!(got, entries, "{name} {ripper:?}");
            assert_eq!(toc.leadout, leadout, "{name}");
            assert_eq!(u64::from(toc.first_audio()), uint(&case["first_audio"]), "{name}");
            assert_eq!(u64::from(toc.last_audio()), uint(&case["last_audio"]), "{name}");
            assert_eq!(toc.hashed(), bytes(&case["hashed"]), "{name}");
            assert_eq!(toc.toc_id().0, hash(&case["toc_id"]), "{name}");
            // Without the cue, only a data track last is seen.
            let bare = Toc::from_rows(&toc_rows(s), &[]).unwrap();
            assert_eq!(bare == toc, entries[0].2, "{name}");
        }
    }
}

/// The TOC rows of a `cd.json` disc: tracks back to back, from LBA 0.
fn disc_rows(disc: &szn_vectors::Value) -> Vec<(u32, u32, u32)> {
    let mut lba = 0u32;
    array(&disc["tracks"])
        .iter()
        .map(|t| {
            let sectors = (uint(&t["frames"]) / 588) as u32;
            let r = (uint(&t["n"]) as u32, lba, lba + sectors - 1);
            lba += sectors;
            r
        })
        .collect()
}

fn disc_values(disc: &szn_vectors::Value) -> Vec<(u32, CdValues)> {
    array(&disc["tracks"])
        .iter()
        .map(|t| {
            let position = CdTrackPosition {
                first_audio: t["first_audio"].as_bool().unwrap(),
                last_audio: t["last_audio"].as_bool().unwrap(),
            };
            let v = CdValues {
                crc32: uint(&t["crc32"]) as u32,
                crc32_skip_zero: uint(&t["crc32_skip_zero"]) as u32,
                ar: Some(AccurateRip { position, ar1: uint(&t["ar1"]) as u32, ar2: uint(&t["ar2"]) as u32 }),
            };
            (uint(&t["n"]) as u32, v)
        })
        .collect()
}

#[test]
fn cd_vectors_bind() {
    let v = load("cd.json");
    for disc in array(&v["discs"]) {
        let name = text(&disc["name"]);
        let r = disc_rows(disc);
        let values = disc_values(disc);
        // The TOC of the rows gives the vector's positions.
        let toc = Toc::from_rows(&r.iter().map(|&(n, start, end)| TocRow { n, start, end }).collect::<Vec<_>>(), &[])
            .unwrap();
        for (n, cd) in &values {
            assert_eq!(toc.position(*n), cd.ar.map(|a| a.position), "{name} {n}");
            assert_eq!(toc.frames(*n), Some(array(&disc["tracks"])[*n as usize - 1]["frames"].as_u64().unwrap()));
        }
        let image = CdValues {
            crc32: uint(&disc["image_crc32"]) as u32,
            crc32_skip_zero: uint(&disc["image_crc32_skip_zero"]) as u32,
            ar: None,
        };
        // EAC with null samples used: Copy CRC = crc32; without: crc32_skip_zero. v2 on odd tracks, v1 on even.
        for null_samples in [true, false] {
            let tracks: Vec<LogTrack> = values
                .iter()
                .map(|(n, cd)| {
                    let ar = cd.ar.unwrap();
                    LogTrack {
                        n: *n,
                        crc: if null_samples { cd.crc32 } else { cd.crc32_skip_zero },
                        ar: vec![if n % 2 == 1 { (2, ar.ar2) } else { (1, ar.ar1) }],
                        ..LogTrack::default()
                    }
                })
                .collect();
            let l = log::parse(&eac_log(&r, &tracks, null_samples, None));
            let s = &l.sessions[0];
            assert_eq!(s.settings.null_samples, Some(null_samples));
            let b = bind(s, &values, None);
            assert!(b.ok(), "{name} null samples {null_samples}: {b:?}");
            assert_eq!(b.checks.len(), 2 * values.len());
            // One changed value fails, and only that one.
            for k in 0..tracks.len() {
                let mut bad = tracks.clone();
                bad[k].crc ^= 1;
                let b = bind(&log::parse(&eac_log(&r, &bad, null_samples, None)).sessions[0], &values, None);
                let f: Vec<_> = b.failures().collect();
                assert_eq!(f.len(), 1, "{name}");
                assert_eq!((f[0].track, f[0].value), (Some(tracks[k].n), Value::EacCopyCrc));
                let mut bad = tracks.clone();
                bad[k].ar[0].1 ^= 0x100;
                let b = bind(&log::parse(&eac_log(&r, &bad, null_samples, None)).sessions[0], &values, None);
                assert_eq!(b.failures().count(), 1, "{name}");
            }
            // The other setting fails wherever the two CRCs differ (tracks with zero samples).
            let wrong = log::parse(&eac_log(&r, &tracks, !null_samples, None));
            let b = bind(&wrong.sessions[0], &values, None);
            let differ = values.iter().filter(|(_, cd)| cd.crc32 != cd.crc32_skip_zero).count();
            assert_eq!(b.failures().count(), differ, "{name}");
            assert!(differ > 0);
            // A range rip: the Copy CRC is the image's, the AccurateRip values are in the summary.
            let range = if null_samples { image.crc32 } else { image.crc32_skip_zero };
            let l = log::parse(&eac_log(&r, &tracks, null_samples, Some(range)));
            let s = &l.sessions[0];
            assert!(s.range, "{name}");
            let b = bind(s, &values, Some(&image));
            assert!(b.ok(), "{name} range: {b:?}");
            assert_eq!(b.checks.len(), 1 + values.len(), "{name} range: {b:?}");
            let l = log::parse(&eac_log(&r, &tracks, null_samples, Some(range ^ 1)));
            assert_eq!(bind(&l.sessions[0], &values, Some(&image)).failures().count(), 1);
        }
        // XLD: CRC32 hash = crc32, CRC32 hash (skip zero) = crc32_skip_zero, both AccurateRip versions.
        let tracks: Vec<LogTrack> = values
            .iter()
            .map(|(n, cd)| {
                let ar = cd.ar.unwrap();
                LogTrack {
                    n: *n,
                    crc: cd.crc32,
                    crc_skip_zero: Some(cd.crc32_skip_zero),
                    ar: vec![(1, ar.ar1), (2, ar.ar2)],
                }
            })
            .collect();
        let l = log::parse(&xld_log(&r, &tracks));
        let b = bind(&l.sessions[0], &values, None);
        assert!(b.ok(), "{name} XLD: {b:?}");
        assert_eq!(b.checks.len(), 4 * values.len());
        let mut bad = tracks.clone();
        bad[0].crc_skip_zero = Some(bad[0].crc_skip_zero.unwrap() ^ 1);
        let f: Vec<_> = bind(&log::parse(&xld_log(&r, &bad)).sessions[0], &values, None).failures().copied().collect();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].value, Value::XldCrcSkipZero);
        // A logged track the release does not have.
        let b = bind(&l.sessions[0], &values[..values.len() - 1], None);
        assert_eq!(b.missing, [values.last().unwrap().0]);
        assert!(!b.ok());
    }
}

#[test]
fn xld_disc_id() {
    // XLD prints AccurateRip's disc ID; ours, from the TOC it lists, must agree.
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/logs/ops/xld/originals");
    let mut n = 0;
    for e in std::fs::read_dir(p).unwrap() {
        let l = log::parse(&std::fs::read(e.unwrap().path()).unwrap());
        for s in &l.sessions {
            let Some([id1, id2, cddb]) = s.xld_disc_id else { continue };
            let toc = Toc::from_rows(&s.toc, &[]).unwrap();
            assert_eq!(toc.accuraterip_ids(), (id1, id2));
            assert_eq!(toc.cddb_id(), cddb);
            n += 1;
        }
    }
    assert_eq!(n, 6, "every OPS XLD log that prints a DiscID");
}

#[test]
fn tags_snapshot_blob() {
    // The tags snapshot of entries.json, rebuilt from its diagnostic notation (byte strings `h'..'` read as hex).
    use szn_model::release::{Picture, TagsFile, TagsSnapshot};
    let v = load("entries.json");
    let blob = array(&v["blobs"]).iter().find(|b| text(&b["name"]).starts_with("tags snapshot")).unwrap();
    let mut diag = String::new();
    let mut rest = text(&blob["diag"]);
    while let Some(i) = rest.find("h'") {
        let end = rest[i + 2..].find('\'').unwrap();
        diag.push_str(&rest[..i]);
        diag.push('"');
        diag.push_str(&rest[i + 2..i + 2 + end]);
        diag.push('"');
        rest = &rest[i + 3 + end..];
    }
    diag.push_str(rest);
    let d: serde_json::Value = serde_json::from_str(&diag).unwrap();
    let files = array(&d["files"])
        .iter()
        .map(|f| TagsFile {
            path: f.get("path").map(|p| text(p).to_owned()),
            disc: f.get("disc").map(|x| uint(x) as u32),
            n: f.get("n").map(|x| uint(x) as u32),
            vendor: bytes(&f["vendor"]),
            comments: array(&f["comments"]).iter().map(bytes).collect(),
            pictures: array(&f["pictures"])
                .iter()
                .map(|p| Picture {
                    picture_type: uint(&p["type"]) as u32,
                    mime: text(&p["mime"]).to_owned(),
                    desc: bytes(&p["desc"]),
                    width: uint(&p["width"]) as u32,
                    height: uint(&p["height"]) as u32,
                    depth: uint(&p["depth"]) as u32,
                    colors: uint(&p["colors"]) as u32,
                    blob: szn_model::BlobHash(hash(&p["blob"])),
                })
                .collect(),
            cuesheet: f.get("cuesheet").map(bytes),
        })
        .collect();
    let t = TagsSnapshot { v: uint(&d["v"]), files };
    let want = bytes(&blob["bytes"]);
    assert_eq!(t.to_cbor(), want);
    assert_eq!(TagsSnapshot::from_cbor(&want).unwrap(), t);
}
