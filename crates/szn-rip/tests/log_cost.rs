//! Security review M7: the log checker's time grows with the log's size, not with its square. Logs a peer's record
//! names reach the checker (the ranking facts, `szn whois`, `szn log`); one of these, of a few hundred KiB, took
//! minutes to hours before (a 256 KiB one: 484 s in a release build). Each case below is the worst found for a part
//! of the scorer and must now take seconds even in a debug build.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::time::{Duration, Instant};

use szn_rip::log;

const HEAD: &str =
    "Exact Audio Copy V1.0 beta 3 from 29. August 2011\n\nEAC extraction logfile from 1. January 2020, 0:00\n\n";

/// The bound for one case; the cases take well under a second in a release build.
const BOUND: Duration = Duration::from_secs(60);

fn check(name: &str, bytes: &[u8]) {
    assert!(bytes.len() <= 1 << 20);
    let at = Instant::now();
    let l = log::parse(bytes);
    let s = log::score::score(&l);
    let t = at.elapsed();
    println!(
        "{name}: {} bytes, {} sessions, score {:?}: {:.2} s",
        bytes.len(),
        l.sessions.len(),
        s.score,
        t.as_secs_f64()
    );
    assert!(t < BOUND, "{name}: {t:?}");
}

/// One track whose body is `Filename x` and then only line ends (`filename_ok` counted the rest of the body again for
/// each line).
#[test]
fn a_filename_followed_by_many_lines() {
    let mut t = String::from(HEAD);
    t.push_str("Track  1\n     Filename C:\\x\n");
    while t.len() + 4 < 256 << 10 {
        t.push('\n');
    }
    t.push_str("  a\n");
    check("filename lines", t.as_bytes());
}

/// An EAC range rip with one `Filename <key>` line per "track" (each key was looked up in the list of tracks so far).
#[test]
fn a_range_rip_with_many_file_names() {
    let mut t = String::from(HEAD);
    t.push_str("Selected range\n");
    let mut k = 0u32;
    loop {
        let line = format!("Filename {k:x}\n");
        if t.len() + line.len() > 256 << 10 {
            break;
        }
        t.push_str(&line);
        k += 1;
    }
    check("range file names", t.as_bytes());
}

/// Many sessions, each with messages of its own (each message was compared with every message so far).
#[test]
fn many_sessions() {
    let mut t = String::new();
    let one = "EAC extraction logfile from 1\nUsed drive  : a\nMedia type : x\nTrack  1\n  a\nEnd of status report\n";
    while t.len() + one.len() <= 256 << 10 {
        t.push_str(one);
    }
    check("sessions", t.as_bytes());
}
