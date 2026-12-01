//! The keep-list decoder (SPEC §5): nothing panics, and a list that decodes re-encodes to exactly the same bytes (a
//! CBOR array of 32-byte strings has one deterministic encoding).
#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_model::codec::{decode_keep_list, encode_keep_list};

fuzz_target!(|data: &[u8]| {
    if let Ok(ids) = decode_keep_list(data) {
        assert_eq!(encode_keep_list(&ids), data, "a keep list re-encodes differently");
    }
});
