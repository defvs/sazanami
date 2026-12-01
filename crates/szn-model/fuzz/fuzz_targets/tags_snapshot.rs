//! The tags snapshot decoder (SPEC §5): nothing panics, and a snapshot that decodes re-encodes to bytes that decode
//! to the same snapshot.
#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_model::TagsSnapshot;

fuzz_target!(|data: &[u8]| {
    let Ok(t) = TagsSnapshot::from_cbor(data) else { return };
    let again = t.to_cbor();
    assert_eq!(TagsSnapshot::from_cbor(&again).as_ref(), Ok(&t), "decode(encode(snapshot)) differs");
    assert_eq!(TagsSnapshot::from_cbor(&again).unwrap().to_cbor(), again, "encoding is not stable");
});
