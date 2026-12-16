//! The public OPS Logchecker fixtures (`tests/fixtures/logs/ops`): every log parses; ripper, version, language and
//! "combined" match `details/`; score and details are compared, with every difference listed here with its reason.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::path::{Path, PathBuf};

use szn_rip::log::{self, score};

fn ops() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/logs/ops")
}

fn json(p: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

/// Known differences from Logchecker: (log, Logchecker's detail line or `score`, our line or score, reason).
const DIFFERENCES: &[(&str, &str, &str, &str)] = &[
    (
        "incorrect_offset",
        "Incorrect read offset for drive. Correct offsets are: 685 (Checked against the following drive(s): nec cd-rw nr-9300a) (-5 points)",
        "",
        NO_DRIVE_TABLE,
    ),
    ("incorrect_offset", "55", "60", NO_DRIVE_TABLE),
];

/// Logchecker checks the read offset against AccurateRip's drive table (its `drives.json`). Sazanami does not ship
/// that table: the import binds the log's CRCs and AccurateRip values to the decoded audio (SPEC §3), which a wrong
/// offset breaks, and looks the disc up in AccurateRip.
const NO_DRIVE_TABLE: &str = "no drive offset table; offsets are checked through the CRC binding instead";

#[test]
fn every_difference_is_used() {
    // Each listed difference names a fixture that exists.
    for d in DIFFERENCES {
        assert!(
            ops().join("eac/originals").join(format!("{}.log", d.0)).exists()
                || ops().join("xld/originals").join(format!("{}.log", d.0)).exists()
        );
        assert!(!d.3.is_empty());
    }
}

#[test]
fn originals_match_details() {
    let mut problems = Vec::new();
    let mut count = 0;
    for dir in ["eac", "xld"] {
        let mut files: Vec<_> =
            std::fs::read_dir(ops().join(dir).join("originals")).unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        for f in files {
            count += 1;
            let name = f.file_stem().unwrap().to_str().unwrap().to_owned();
            let exp = json(&ops().join(dir).join("details").join(format!("{name}.json")));
            let l = log::parse(&std::fs::read(&f).unwrap());
            let sc = score::score(&l);
            let ripper = l.ripper.map(|r| r.name());
            if ripper != exp["ripper"].as_str() {
                problems.push(format!("{name}: ripper {ripper:?} != {}", exp["ripper"]));
            }
            if l.version.as_deref() != exp["version"].as_str() {
                problems.push(format!("{name}: version {:?} != {}", l.version, exp["version"]));
            }
            if l.language != exp["language"].as_str().unwrap() {
                problems.push(format!("{name}: language {} != {}", l.language, exp["language"]));
            }
            if l.combined() != exp["combined"].as_bool().unwrap() {
                problems.push(format!("{name}: combined {} != {}", l.combined(), exp["combined"]));
            }
            let want: Vec<String> =
                exp["details"].as_array().unwrap().iter().map(|d| d.as_str().unwrap().to_owned()).collect();
            let got = sc.details();
            let allowed = |a: &str, b: &str| DIFFERENCES.iter().any(|d| d.0 == name && d.1 == a && d.2 == b);
            let want_score = exp["score"].as_i64().unwrap() as i32;
            if sc.score != Some(want_score) && !allowed(&want_score.to_string(), &sc.score.unwrap_or(-999).to_string())
            {
                problems.push(format!("{name}: score {:?} != {want_score}", sc.score));
            }
            for w in &want {
                if !got.contains(w) && !allowed(w, "") {
                    problems.push(format!("{name}: missing detail {w:?}"));
                }
            }
            for g in &got {
                if !want.contains(g) && !allowed("", g) {
                    problems.push(format!("{name}: extra detail {g:?}"));
                }
            }
            let common_want: Vec<&String> = want.iter().filter(|w| got.contains(w)).collect();
            let common_got: Vec<&String> = got.iter().filter(|g| want.contains(g)).collect();
            if common_want != common_got {
                problems.push(format!("{name}: order {got:?} vs {want:?}"));
            }
        }
    }
    assert_eq!(count, 39);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// What a translated log and its English version must agree on.
fn essentials(l: &log::RipLog) -> Vec<String> {
    l.sessions
        .iter()
        .map(|s| {
            let tracks: Vec<String> = s
                .tracks
                .iter()
                .map(|t| {
                    format!(
                        "{:?} {:?} {:?} {:?} {:?} {:?}",
                        t.n, t.test_crc, t.copy_crc, t.crc_skip_zero, t.pregap, t.ar
                    )
                })
                .collect();
            format!("{:?}\n{:?}\n{:?}\n{:?}\n{}", s.toc, s.settings, s.range, s.ar_summary, tracks.join("\n"))
        })
        .collect()
}

#[test]
fn translated_logs_match_english() {
    let mut n = 0;
    for lang in ["cs", "it", "jp", "ko", "pl", "zh"] {
        for i in 1..=2 {
            let dir = ops().join("eac/utf8").join(lang);
            let (f, e) = (dir.join(format!("{i}.log")), dir.join(format!("{i}_en.log")));
            if !f.exists() {
                continue;
            }
            n += 1;
            let tl = log::parse(&std::fs::read(&f).unwrap());
            let en = log::parse(&std::fs::read(&e).unwrap());
            assert_eq!(tl.language, if lang == "jp" { "jp" } else { lang }, "{lang}/{i}");
            assert_eq!(en.language, "en", "{lang}/{i}_en");
            assert!(!tl.sessions.is_empty() && !tl.sessions[0].tracks.is_empty(), "{lang}/{i}");
            let (a, b) = (essentials(&tl), essentials(&en));
            for (x, y) in a.iter().zip(&b) {
                for (lx, ly) in x.lines().zip(y.lines()) {
                    assert_eq!(lx, ly, "{lang}/{i}");
                }
            }
            assert_eq!(a, b, "{lang}/{i}");
        }
    }
    assert_eq!(n, 7);
}

/// Logs whose expected state is not what the presence of a checksum line gives: Logchecker's states come from its
/// checksum validators, which Sazanami does not run (it reports presence only).
const CHECKSUM_EXCEPTIONS: &[(&str, &str)] = &[
    (
        "eac/checksum/03.log",
        "re-encoded to UTF-8: the EAC validator reads UTF-16LE only and finds no checksum; the line is there",
    ),
    (
        "eac/checksum/06.log",
        "re-encoded to UTF-8: the EAC validator reads UTF-16LE only and finds no checksum; the line is there",
    ),
    (
        "eac/checksum/07.log",
        "re-encoded to UTF-8: the EAC validator reads UTF-16LE only and finds no checksum; the line is there",
    ),
    (
        "eac/checksum/04.log",
        "a dashed line follows the checksum line: the EAC validator counts it as a further, unsigned log",
    ),
    (
        "eac/checksum/25.log",
        "a dashed line follows the checksum line: the EAC validator counts it as a further, unsigned log",
    ),
    (
        "eac/checksum/21.log",
        "an XLD log in the EAC set: the EAC validator finds no EAC checksum; the XLD signature is there",
    ),
    (
        "eac/checksum/22.log",
        "an XLD log in the EAC set: the EAC validator finds no EAC checksum; the XLD signature is there",
    ),
    (
        "eac/checksum/23.log",
        "an XLD log in the EAC set: the EAC validator finds no EAC checksum; the XLD signature is there",
    ),
];

#[test]
fn checksum_presence() {
    let exp = json(&ops().join("checksum_expected.json"));
    let mut n = 0;
    for (dir, files) in exp.as_object().unwrap() {
        for (file, state) in files.as_object().unwrap() {
            n += 1;
            let l = log::parse(&std::fs::read(ops().join(dir).join(file)).unwrap());
            let mut want = state.as_str().unwrap() != "checksum_missing";
            if let Some(x) = CHECKSUM_EXCEPTIONS.iter().find(|x| x.0 == format!("{dir}/{file}")) {
                assert!(!x.1.is_empty());
                want = !want;
            }
            assert_eq!(l.has_checksum(), want, "{dir}/{file}: {state}");
        }
    }
    assert!(n >= 35, "{n}");
}
