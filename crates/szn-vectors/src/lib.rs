//! The golden test vectors of SPEC Appendix A (`tests/vectors/*.json`), for every crate's tests.
//!
//! ```no_run
//! let pcm = szn_vectors::load("pcm.json");
//! for case in pcm["cases"].as_array().unwrap() {
//!     let s = szn_vectors::bytes(&case["s"]);
//!     let pcm_id = szn_vectors::hash(&case["pcm_id"]);
//!     # let _ = (s, pcm_id);
//! }
//! ```
//!
//! Byte strings are lowercase hex in the files. The generator is `tools/vectors/gen.py`; the vectors are
//! cross-checked against third-party crates in this crate's `tests/crosscheck.rs`.

#![allow(clippy::disallowed_methods, reason = "never runs on a phone: plain files on the host")]

use std::path::PathBuf;

pub use serde_json::Value;

/// The `tests/vectors` folder of the repository.
pub fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/vectors")
}

/// Every vector file name of SPEC Appendix A.
pub const FILES: [&str; 14] = [
    "pcm.json",
    "cd.json",
    "toc.json",
    "version.json",
    "entries.json",
    "groups.json",
    "cbor_reject.json",
    "keys.json",
    "phrase.json",
    "dht.json",
    "outboard.json",
    "pieces.json",
    "paths.json",
    "normalise.json",
];

/// Reads and parses one vector file, panicking with its path when it is missing or malformed.
pub fn load(name: &str) -> Value {
    let path = dir().join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A hex string field as bytes.
pub fn bytes(v: &Value) -> Vec<u8> {
    let s = v.as_str().unwrap_or_else(|| panic!("not a hex string: {v}"));
    hex::decode(s).unwrap_or_else(|e| panic!("bad hex {s:?}: {e}"))
}

/// A 64-character hex string field as 32 bytes.
pub fn hash(v: &Value) -> [u8; 32] {
    bytes(v).try_into().unwrap_or_else(|_| panic!("not 32 bytes: {v}"))
}

/// An unsigned integer field.
pub fn uint(v: &Value) -> u64 {
    v.as_u64().unwrap_or_else(|| panic!("not an unsigned integer: {v}"))
}

/// A text field.
pub fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

/// An array field.
pub fn array(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap_or_else(|| panic!("not an array: {v}"))
}

/// The synthetic noise of the vectors (tools/vectors/README.md): `count` samples of `bits` bits from `seed`.
pub fn lcg_samples(seed: u32, count: usize, bits: u32) -> Vec<i32> {
    let mut x = seed;
    (0..count)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x as i32) >> (32 - bits)
        })
        .collect()
}
