//! The entry decoder (SPEC §5) on arbitrary bytes, as `entry_bytes` and as a wire `[entry_bytes, sig]`:
//! - nothing panics;
//! - strict CBOR has one encoding: bytes that decode re-encode to themselves;
//! - an entry that decodes re-encodes to bytes that decode to the same entry, and the stateless validity checks, the
//!   references and `evaluate` run on it;
//! - search normalisation runs on its text.
#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_model::validity::{KeyState, check_stateless, evaluate};
use szn_model::{EntryBody, SignedEntry, cbor, decode_entry, decode_envelope, entry_id, refs, search};

fn check(bytes: &[u8]) {
    if let Ok(v) = cbor::decode_strict(bytes) {
        assert_eq!(cbor::encode(&v), bytes, "strict CBOR decoded but re-encodes differently");
    }
    if let Ok(env) = decode_envelope(bytes) {
        let _ = env.entry_type();
        let _ = env.body();
    }
    let Ok(entry) = decode_entry(bytes) else { return };
    let id = entry_id(bytes);
    let _ = check_stateless(&entry);
    let _ = refs::mentions(&entry);
    let _ = refs::small_blobs(&entry);
    let mut keys = KeyState::new(entry.author);
    keys.add(id, &entry);
    let _ = evaluate(&entry, &id, &keys, None, entry.ts);
    let _ = keys.missing_keep_blobs();
    if let EntryBody::Release(r) = &entry.body {
        let _ = search::normalise(&r.title);
        let _ = szn_model::version_id(r);
    }
    if let Some(again) = entry.encode() {
        let back = decode_entry(&again).expect("a re-encoded entry decodes");
        assert_eq!(back, entry, "decode(encode(entry)) differs");
        assert_eq!(back.encode().as_deref(), Some(again.as_slice()), "encoding is not stable");
    }
}

fuzz_target!(|data: &[u8]| {
    check(data);
    if let Ok(w) = SignedEntry::from_wire(data) {
        assert_eq!(w.to_wire(), data, "a wire entry re-encodes differently");
        check(&w.entry_bytes);
    }
});
