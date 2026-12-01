//! Key text (SPEC §1) against the `bech32` crate: on any text, our strict decoder accepts exactly what the crate's
//! bech32m decoder plus the strict checks (HRP, zero padding, 32 bytes) accept, with the same key, and an accepted
//! key prints back as the lowercased text.
//!
//! Random text almost never has a valid checksum, so most inputs are built: a valid key or arbitrary data with a
//! bech32m or bech32 checksum and an HRP from the input, then mutated (case changes, one character replaced,
//! inserted or removed).
#![no_main]

use bech32::primitives::decode::CheckedHrpstring;
use bech32::{Bech32, Bech32m, ByteIterExt, Fe32, Fe32IterExt, Hrp};
use libfuzzer_sys::fuzz_target;
use szn_model::{KeyRole, key_from_text, key_to_text, parse_follow};

/// The crate's decoder with SPEC §1's strict checks.
fn theirs(s: &str, hrp: &str) -> Option<[u8; 32]> {
    let c = CheckedHrpstring::new::<Bech32m>(s).ok()?;
    if c.hrp().as_str().to_ascii_lowercase() != hrp {
        return None;
    }
    c.validate_segwit_padding().ok()?;
    c.byte_iter().collect::<Vec<u8>>().try_into().ok()
}

fn build(data: &[u8]) -> Option<String> {
    let (&mode, rest) = data.split_first()?;
    let (&h, rest) = rest.split_first().unwrap_or((&0, &[]));
    let hrp = match h % 6 {
        0 | 1 => "szn".to_string(),
        2 | 3 => "szd".to_string(),
        4 => "sz".to_string(),
        _ => rest.iter().take(1 + (h as usize >> 3) % 4).map(|b| char::from(33 + b % 94)).collect(),
    };
    let hrp = Hrp::parse(&hrp).ok()?;
    let fes: Vec<Fe32> = if mode & 1 == 0 {
        let mut key = [0u8; 32];
        for (k, b) in key.iter_mut().zip(rest) {
            *k = *b;
        }
        key.iter().copied().bytes_to_fes().collect()
    } else {
        rest.iter().take(80).map(|b| Fe32::try_from(b % 32).unwrap()).collect()
    };
    let text: String = if mode & 2 == 0 {
        fes.iter().copied().with_checksum::<Bech32m>(&hrp).chars().collect()
    } else {
        fes.iter().copied().with_checksum::<Bech32>(&hrp).chars().collect()
    };
    let mut chars: Vec<char> = text.chars().collect();
    let tail = rest.get(32..).unwrap_or(&[]);
    let at = |n: usize| tail.get(n).map_or(0, |b| *b as usize);
    match (mode >> 2) % 6 {
        0 => {}
        1 => chars.iter_mut().for_each(|c| *c = c.to_ascii_uppercase()),
        2 => {
            let i = at(0) % chars.len();
            chars[i] = chars[i].to_ascii_uppercase();
        }
        3 => {
            let i = at(0) % chars.len();
            chars[i] = char::from(at(1) as u8);
        }
        4 => chars.insert(at(0) % (chars.len() + 1), char::from(at(1) as u8)),
        _ => {
            chars.remove(at(0) % chars.len());
        }
    }
    Some(chars.into_iter().collect())
}

fn compare(s: &str) {
    for (role, hrp) in [(KeyRole::Identity, "szn"), (KeyRole::Device, "szd")] {
        let ours = key_from_text(s, role).ok().map(|k| k.0);
        assert_eq!(ours, theirs(s, hrp), "{s:?} as {hrp}");
        if let Some(k) = ours {
            assert_eq!(key_to_text(&szn_model::PublicKey(k), role), s.to_ascii_lowercase());
        }
    }
    let _ = parse_follow(s);
}

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        compare(s);
    }
    if let Some(s) = build(data) {
        compare(&s);
    }
});
