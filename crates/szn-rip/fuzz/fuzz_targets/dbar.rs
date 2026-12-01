//! AccurateRip dBAR files, and the check of track CRCs against them.

#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_rip::accuraterip;

fuzz_target!(|data: &[u8]| {
    if let Ok(recs) = accuraterip::parse(data) {
        let tracks: Vec<(u32, u32, u32)> = (0..=100u32).map(|n| (n, n.wrapping_mul(7), n.wrapping_mul(11))).collect();
        let _ = accuraterip::check(&recs, &tracks);
    }
});
