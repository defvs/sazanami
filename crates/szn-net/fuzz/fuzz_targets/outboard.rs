//! Outboards from peers: `verify` and `verify_piece` on any root, size and bytes never panic; for real data, the
//! outboard verifies and any corrupted byte of it is caught.

#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_net::outboard;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, d)) = data.split_first() else { return };
    if d.len() < 48 {
        return;
    }
    let root: [u8; 32] = d[..32].try_into().unwrap();
    let n = u64::from_le_bytes(d[32..40].try_into().unwrap());
    let k = u32::from_le_bytes(d[40..44].try_into().unwrap()) % 8;
    let rest = &d[48..];
    if mode % 16 != 0 {
        // Arbitrary (most runs; the real-data runs below are slow): a size near the bytes given, or any size.
        let size = if d[44] & 1 == 0 { n % (rest.len() as u64 * 4 + 1) } else { n };
        let _ = outboard::verify(&root, size, rest);
        let split = (d[45] as usize * 64).min(rest.len());
        let _ = outboard::verify_piece(&root, size, &rest[..split], k, &rest[split..]);
        return;
    }
    // Real data: up to 1 MiB (64 blocks, so trees of every shape up to 6 levels and odd tails) built from the input.
    let size = (n % ((1 << 20) + 1)) as usize;
    if rest.is_empty() {
        return;
    }
    let mut bytes = vec![0u8; size];
    for c in bytes.chunks_mut(rest.len()) {
        c.copy_from_slice(&rest[..c.len()]);
    }
    let (root, mut ob) = outboard::create(&bytes);
    assert!(outboard::verify(&root, size as u64, &ob).is_ok());
    if !ob.is_empty() {
        let i = u32::from_le_bytes(d[44..48].try_into().unwrap()) as usize % ob.len();
        ob[i] ^= 1 << (d[0] % 8);
        assert!(outboard::verify(&root, size as u64, &ob).is_err(), "a corrupted outboard verified");
    }
});
