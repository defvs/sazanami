//! Post-order outboards with 16 KiB blocks (SPEC §4) and the checks of §9: an outboard against its root and size,
//! and a piece (1 MiB, block-aligned) against an outboard.
//!
//! The tree is BLAKE3's: over `n ≥ 2` blocks the left subtree holds the largest power of two of blocks below `n`.
//! The outboard lists, for every node above block level in post-order, its children's chaining values (64 bytes).

use blake3::hazmat::{ChainingValue, HasherExt, Mode, merge_subtrees_non_root, merge_subtrees_root};
use szn_model::{Error, Result};

use crate::pieces::byte_range;

/// Block size: 16 chunks of 1 KiB (`BlockSize::from_chunk_log(4)`).
pub const BLOCK: u64 = 16_384;

/// Number of blocks of data of `size` bytes (at least 1).
pub fn blocks(size: u64) -> u64 {
    size.div_ceil(BLOCK).max(1)
}

/// Length of the outboard of data of `size` bytes: `64 × (blocks − 1)`.
pub fn outboard_len(size: u64) -> u64 {
    64 * (blocks(size) - 1)
}

/// The largest power of two below `n` (`n ≥ 2`): the left subtree's block count.
fn left_blocks(n: u64) -> u64 {
    debug_assert!(n >= 2);
    1 << (63 - (n - 1).leading_zeros())
}

fn block_cv(index: u64, data: &[u8]) -> ChainingValue {
    let mut h = blake3::Hasher::new();
    h.set_input_offset(index * BLOCK);
    h.update(data);
    h.finalize_non_root()
}

fn pair(ob: &[u8], index: u64) -> (ChainingValue, ChainingValue) {
    let at = index as usize * 64;
    (ob[at..at + 32].try_into().unwrap(), ob[at + 32..at + 64].try_into().unwrap())
}

/// The outboard of `data` and its root (= `BLAKE3(data)`).
pub fn create(data: &[u8]) -> ([u8; 32], Vec<u8>) {
    fn rec(data: &[u8], s: u64, n: u64, out: &mut Vec<u8>) -> ChainingValue {
        if n == 1 {
            let start = (s * BLOCK) as usize;
            let end = (start + BLOCK as usize).min(data.len());
            return block_cv(s, &data[start..end]);
        }
        let l = left_blocks(n);
        let left = rec(data, s, l, out);
        let right = rec(data, s + l, n - l, out);
        out.extend_from_slice(&left);
        out.extend_from_slice(&right);
        merge_subtrees_non_root(&left, &right, Mode::Hash)
    }
    let size = data.len() as u64;
    let n = blocks(size);
    let root = *blake3::hash(data).as_bytes();
    if n == 1 {
        return (root, Vec::new());
    }
    let mut out = Vec::with_capacity(outboard_len(size) as usize);
    let l = left_blocks(n);
    let left = rec(data, 0, l, &mut out);
    let right = rec(data, l, n - l, &mut out);
    out.extend_from_slice(&left);
    out.extend_from_slice(&right);
    debug_assert_eq!(*merge_subtrees_root(&left, &right, Mode::Hash).as_bytes(), root);
    (root, out)
}

/// Checks a whole outboard: its length for `size`, every node against its parent, and the top node against `root`.
/// An outboard of data of 16 KiB or less is empty and the data is checked against `root` directly.
pub fn verify(root: &[u8; 32], size: u64, ob: &[u8]) -> Result<()> {
    if ob.len() as u64 != outboard_len(size) {
        return Err(Error::Verify(format!("outboard of {} bytes for size {size}", ob.len())));
    }
    let n = blocks(size);
    if n == 1 {
        return Ok(());
    }
    // Checks the children of the node over `n` blocks whose subtree's pairs start at `p`; returns nothing, the
    // node's own chaining value is checked by its parent (or against the root).
    fn rec(ob: &[u8], p: u64, n: u64) -> Result<()> {
        let (left, right) = pair(ob, p + n - 2);
        let l = left_blocks(n);
        if l >= 2 {
            let (a, b) = pair(ob, p + l - 2);
            if merge_subtrees_non_root(&a, &b, Mode::Hash) != left {
                return Err(Error::Verify("outboard node does not match its parent".into()));
            }
            rec(ob, p, l)?;
        }
        if n - l >= 2 {
            let (a, b) = pair(ob, p + n - 3);
            if merge_subtrees_non_root(&a, &b, Mode::Hash) != right {
                return Err(Error::Verify("outboard node does not match its parent".into()));
            }
            rec(ob, p + l - 1, n - l)?;
        }
        Ok(())
    }
    let (left, right) = pair(ob, n - 2);
    if merge_subtrees_root(&left, &right, Mode::Hash).as_bytes() != root {
        return Err(Error::Verify("outboard root does not match".into()));
    }
    rec(ob, 0, n)
}

/// Checks piece `k` (bytes `[k·2^20, min(size, (k+1)·2^20))`) of data of `size` bytes against an outboard and its
/// root, from the root down to the piece's blocks. The outboard need not have been checked with [`verify`].
pub fn verify_piece(root: &[u8; 32], size: u64, ob: &[u8], k: u32, data: &[u8]) -> Result<()> {
    let range = byte_range(size, k).ok_or_else(|| Error::Invalid(format!("no piece {k} in {size} bytes")))?;
    if data.len() as u64 != range.end - range.start {
        return Err(Error::Verify(format!("piece {k} has {} bytes, expected {}", data.len(), range.end - range.start)));
    }
    if ob.len() as u64 != outboard_len(size) {
        return Err(Error::Verify(format!("outboard of {} bytes for size {size}", ob.len())));
    }
    let n = blocks(size);
    if n == 1 {
        return if blake3::hash(data).as_bytes() == root {
            Ok(())
        } else {
            Err(Error::Verify("data does not match its hash".into()))
        };
    }
    let first = range.start / BLOCK;
    let end = range.end.div_ceil(BLOCK);
    let block_data = |j: u64| {
        let a = (j * BLOCK - range.start) as usize;
        let b = (((j + 1) * BLOCK).min(size) - range.start) as usize;
        &data[a..b]
    };
    struct Walk<'a, F: Fn(u64) -> &'a [u8]> {
        ob: &'a [u8],
        first: u64,
        end: u64,
        block_data: F,
    }
    impl<'a, F: Fn(u64) -> &'a [u8]> Walk<'a, F> {
        fn child(&self, p: u64, s: u64, n: u64, cv: &ChainingValue) -> Result<()> {
            if s + n <= self.first || s >= self.end {
                return Ok(());
            }
            if n == 1 {
                return if block_cv(s, (self.block_data)(s)) == *cv {
                    Ok(())
                } else {
                    Err(Error::Verify(format!("block {s} does not match the outboard")))
                };
            }
            let (left, right) = pair(self.ob, p + n - 2);
            if merge_subtrees_non_root(&left, &right, Mode::Hash) != *cv {
                return Err(Error::Verify("outboard node does not match its parent".into()));
            }
            self.node(p, s, n, &left, &right)
        }

        fn node(&self, p: u64, s: u64, n: u64, left: &ChainingValue, right: &ChainingValue) -> Result<()> {
            let l = left_blocks(n);
            self.child(p, s, l, left)?;
            self.child(p + l - 1, s + l, n - l, right)
        }
    }
    let (left, right) = pair(ob, n - 2);
    if merge_subtrees_root(&left, &right, Mode::Hash).as_bytes() != root {
        return Err(Error::Verify("outboard root does not match".into()));
    }
    Walk { ob, first, end, block_data }.node(0, 0, n, &left, &right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pieces::piece_count;

    fn input(size: u64) -> Vec<u8> {
        (0..size).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn vectors() {
        let v = szn_vectors::load("outboard.json");
        let cases = szn_vectors::array(&v["cases"]);
        assert_eq!(cases.len(), 7);
        for case in cases {
            let size = szn_vectors::uint(&case["size"]);
            let data = input(size);
            let (root, ob) = create(&data);
            assert_eq!(root, szn_vectors::hash(&case["root"]), "size {size}");
            assert_eq!(blocks(size), szn_vectors::uint(&case["blocks"]));
            assert_eq!(ob.len() as u64, szn_vectors::uint(&case["outboard_len"]));
            assert_eq!(*blake3::hash(&ob).as_bytes(), szn_vectors::hash(&case["outboard_blake3"]));
            if let Some(hex) = case["outboard"].as_str()
                && !hex.is_empty()
            {
                assert_eq!(ob, szn_vectors::bytes(&case["outboard"]));
            }
            verify(&root, size, &ob).unwrap();
            for k in 0..piece_count(size) {
                let r = byte_range(size, k).unwrap();
                verify_piece(&root, size, &ob, k, &data[r.start as usize..r.end as usize]).unwrap();
            }
        }
    }

    #[test]
    fn bad_outboards_and_pieces() {
        for size in [16_385u64, 49_152, 82_020, 1_048_592, 3 * (1 << 20) + 5 * 16384 + 7] {
            let data = input(size);
            let (root, ob) = create(&data);
            // Every byte of the outboard matters.
            for at in (0..ob.len()).step_by(ob.len().div_ceil(97).max(1)) {
                let mut bad = ob.clone();
                bad[at] ^= 1;
                assert!(verify(&root, size, &bad).is_err(), "size {size}, byte {at}");
            }
            assert!(verify(&root, size, &ob[..ob.len() - 64]).is_err());
            assert!(verify(&root, size + 1, &ob).is_err() || blocks(size + 1) == blocks(size));
            let mut wrong_root = root;
            wrong_root[0] ^= 1;
            assert!(verify(&wrong_root, size, &ob).is_err());
            for k in 0..piece_count(size) {
                let r = byte_range(size, k).unwrap();
                let piece = &data[r.start as usize..r.end as usize];
                for at in [0, piece.len() / 2, piece.len() - 1] {
                    let mut bad = piece.to_vec();
                    bad[at] ^= 0x80;
                    assert!(verify_piece(&root, size, &ob, k, &bad).is_err(), "size {size} piece {k} byte {at}");
                }
                assert!(verify_piece(&root, size, &ob, k, &piece[1..]).is_err());
                // A corrupt outboard node on the piece's path is caught too.
                let mut bad_ob = ob.clone();
                let last = bad_ob.len() - 1;
                bad_ob[last] ^= 1;
                assert!(verify_piece(&root, size, &bad_ob, k, piece).is_err());
            }
            assert!(verify_piece(&root, size, &ob, piece_count(size), &[]).is_err());
        }
        // Data of 16 KiB or less is checked against its hash.
        let small = input(100);
        let (root, ob) = create(&small);
        assert!(ob.is_empty());
        verify(&root, 100, &ob).unwrap();
        verify_piece(&root, 100, &ob, 0, &small).unwrap();
        assert!(verify_piece(&root, 100, &ob, 0, &small[..99]).is_err());
        assert!(verify(&root, 100, &[0; 64]).is_err());
    }
}
