//! AccurateRip lookups for the owner's sample discs, opt-in because they use the network (at most five requests):
//!
//! `cargo test -p szn-rip --test samples_accuraterip -- --ignored --nocapture`
//!
//! The TOCs come from the EAC logs, the CRCs from the logs' AccurateRip v2 lines: every track the log calls
//! accurately ripped must match a record of the disc's dBAR file. Skips with a message when the samples are missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use szn_rip::accuraterip::{self, Lookup};
use szn_rip::log::{self, ArStatus};
use szn_rip::toc::Toc;

#[test]
#[ignore = "network: looks the sample discs up on accuraterip.com"]
fn owner_discs_on_accuraterip() {
    let Some(samples) = common::samples() else { return };
    // Discs the logs found in the database first, then one they did not; five requests at most.
    let mut with = Vec::new();
    let mut without = Vec::new();
    for z in common::sample_zips(&samples, "cd") {
        let (name, bytes) = common::zip_members(&z, ".log").pop().unwrap();
        let l = log::parse(&bytes);
        let s = &l.sessions[0];
        let toc = Toc::from_rows(&s.toc, &[]).unwrap();
        let mut accurate = Vec::new();
        for t in &s.tracks {
            for r in &t.ar {
                if let (Some(n), Some(2), Some(crc), ArStatus::Accurate { confidence, .. }) =
                    (t.n, r.version, r.crc, &r.status)
                {
                    accurate.push((n, crc, *confidence));
                }
            }
        }
        if accurate.is_empty() { without.push((name, toc, accurate)) } else { with.push((name, toc, accurate)) }
    }
    with.truncate(4);
    with.extend(without.into_iter().take(1));
    let (mut tracks, mut found) = (0, 0);
    for (name, toc, accurate) in with {
        let res = accuraterip::lookup(&toc).unwrap();
        match &res {
            Lookup::Found(recs) => {
                found += 1;
                let (id1, id2) = toc.accuraterip_ids();
                assert!(recs.iter().all(|r| (r.id1, r.id2, r.cddb) == (id1, id2, toc.cddb_id())), "{name}");
                let values: Vec<(u32, u32, u32)> = accurate.iter().map(|&(n, crc, _)| (n, 0, crc)).collect();
                for (r, &(n, _, log_conf)) in accuraterip::check(recs, &values).iter().zip(&accurate) {
                    assert!(r.v2 > 0, "{name}: track {n} does not match");
                    eprintln!("{name}: track {n}: confidence {} now, {log_conf} in the log, total {}", r.v2, r.total);
                    tracks += 1;
                }
                eprintln!("{name}: {} records", recs.len());
            }
            Lookup::NotFound => {
                assert!(accurate.is_empty(), "{name}: the log found it, the database does not");
                eprintln!("{name}: not in the database");
            }
        }
    }
    eprintln!("{found} discs found, {tracks} tracks matched");
    assert!(found > 0);
}
