//! Proves the pinned `negentropy` crate fits `/szn/feed/1` (SPEC §9): protocol V1 (0x61), items (u64 ts, 32-byte
//! entry_id), `frame_size_limit` 60,000, and a reconciliation that ends with exactly the IDs each side lacks, over
//! several round trips once the sets exceed one frame.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use negentropy::{Id, Negentropy, NegentropyStorageVector};

fn id(n: u32) -> [u8; 32] {
    *blake3::hash(&n.to_le_bytes()).as_bytes()
}

fn storage(items: impl Iterator<Item = u32>) -> NegentropyStorageVector {
    let mut s = NegentropyStorageVector::new();
    for n in items {
        s.insert(1_796_126_400_000 + n as u64, Id::from_byte_array(id(n))).unwrap();
    }
    s.seal().unwrap();
    s
}

#[test]
fn reconcile_large_sets() {
    assert_eq!(negentropy::PROTOCOL_VERSION, 0x61);
    // Client holds 0..30000 except multiples of 7; server holds 0..30000 except multiples of 11, plus 30000..31000.
    let client = storage((0..30_000).filter(|n| n % 7 != 0));
    let server = storage((0..31_000).filter(|n| n % 11 != 0 || *n >= 30_000));
    let mut c = Negentropy::borrowed(&client, 60_000).unwrap();
    let mut s = Negentropy::borrowed(&server, 60_000).unwrap();

    let mut msg = c.initiate().unwrap();
    let (mut have, mut need) = (Vec::new(), Vec::new());
    let mut rounds = 0;
    loop {
        assert!(msg.len() <= 60_000, "frame of {} bytes", msg.len());
        let reply = s.reconcile(&msg).unwrap();
        rounds += 1;
        match c.reconcile_with_ids(&reply, &mut have, &mut need).unwrap() {
            Some(next) => msg = next,
            None => break,
        }
    }
    let mut want_have: Vec<[u8; 32]> = (0..30_000).filter(|n| n % 11 == 0 && n % 7 != 0).map(id).collect();
    let mut want_need: Vec<[u8; 32]> =
        (0..31_000).filter(|n| *n >= 30_000 || (n % 7 == 0 && n % 11 != 0)).map(id).collect();
    let mut have: Vec<[u8; 32]> = have.iter().map(|i| **i).collect();
    let mut need: Vec<[u8; 32]> = need.iter().map(|i| **i).collect();
    for v in [&mut want_have, &mut want_need, &mut have, &mut need] {
        v.sort();
    }
    let lens = (have.len(), want_have.len(), need.len(), want_need.len());
    assert!(have == want_have && need == want_need, "have/want_have/need/want_need lengths {lens:?}");
    assert!(rounds > 1, "expected several rounds, got {rounds}");
}
