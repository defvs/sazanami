//! Outboards (SPEC §4): the bao-tree 0.17 post-order outboard of `S` or of a blob, with 16 KiB blocks, and checks of
//! pieces and whole outboards against the root.
//!
//! The outboard holds, for every node above block level in post-order, the pair (left child hash ‖ right child
//! hash). The tree is BLAKE3's: a node of `len` bytes has a left child of `left_subtree_len(len)` bytes (the largest
//! power-of-two number of 1 KiB chunks below the node's), and a node of at most one block is a leaf. A node with `n`
//! blocks holds `n − 1` pairs, its left child's first, then its right child's, then its own.

use std::io::{Read, Write};

use bao_tree::io::outboard::PostOrderMemOutboard;
use bao_tree::{BaoTree, BlockSize};
use blake3::hazmat::{ChainingValue, HasherExt, Mode, left_subtree_len, merge_subtrees_non_root, merge_subtrees_root};
use szn_model::{Error, Result};

use crate::invalid;

/// Block size in 1 KiB chunks, as a power of two (16 KiB blocks).
pub const CHUNK_LOG: u8 = 4;

/// Block size in bytes.
pub const BLOCK_BYTES: u64 = 1024 << CHUNK_LOG;

/// The bao-tree block size of Sazanami's outboards.
pub fn block_size() -> BlockSize {
    BlockSize::from_chunk_log(CHUNK_LOG)
}

/// Number of blocks of data of `len` bytes (data of 0 bytes has one).
fn blocks(len: u64) -> u64 {
    len.div_ceil(BLOCK_BYTES).max(1)
}

/// Length of the outboard of data of `size` bytes: `64 × (ceil(size / 16384) − 1)`.
pub fn outboard_len(size: u64) -> u64 {
    64 * (blocks(size) - 1)
}

/// The root (BLAKE3 hash) and outboard of data held in memory.
pub fn outboard(data: &[u8]) -> ([u8; 32], Vec<u8>) {
    let ob = PostOrderMemOutboard::create(data, block_size());
    (*ob.root.as_bytes(), ob.data)
}

/// Computes the outboard of exactly `size` bytes read from `data`, writing it to `out` as it goes (post-order writes
/// are sequential), and returns the root.
pub fn outboard_streaming(data: impl Read, size: u64, out: impl Write) -> Result<[u8; 32]> {
    let tree = BaoTree::new(size, block_size());
    let root = bao_tree::io::sync::outboard_post_order(data, tree, out)?;
    Ok(*root.as_bytes())
}

fn subtree_hash(start: u64, data: &[u8], is_root: bool) -> ChainingValue {
    if is_root {
        *blake3::hash(data).as_bytes()
    } else {
        let mut h = blake3::Hasher::new();
        h.set_input_offset(start);
        h.update(data);
        h.finalize_non_root()
    }
}

fn parent(left: &ChainingValue, right: &ChainingValue, is_root: bool) -> ChainingValue {
    if is_root {
        *merge_subtrees_root(left, right, Mode::Hash).as_bytes()
    } else {
        merge_subtrees_non_root(left, right, Mode::Hash)
    }
}

fn verify_err(msg: impl Into<String>) -> Error {
    Error::Verify(msg.into())
}

/// An outboard being read: the pairs by post-order index.
struct Pairs<'a>(&'a [u8]);

impl Pairs<'_> {
    fn get(&self, index: u64) -> (ChainingValue, ChainingValue) {
        let o = (index * 64) as usize;
        let p = &self.0[o..o + 64];
        (p[..32].try_into().unwrap(), p[32..].try_into().unwrap())
    }

    /// The node `[start, end)` whose pairs start at index `base`, split into its children: `(mid, left base, right
    /// base, own index)`.
    fn split(start: u64, end: u64, base: u64) -> (u64, u64, u64, u64) {
        let len = end - start;
        let left = left_subtree_len(len);
        let (nl, nr) = (blocks(left), blocks(len - left));
        (start + left, base, base + nl - 1, base + nl - 1 + nr - 1)
    }

    /// Whether `data` (bytes `[b0, b0 + data.len())`) hashes to `expected` within node `[start, end)`.
    fn check(&self, node: (u64, u64, bool), expected: &ChainingValue, base: u64, b0: u64, data: &[u8]) -> bool {
        let (start, end, is_root) = node;
        let b1 = b0 + data.len() as u64;
        if b0 <= start && end <= b1 {
            return subtree_hash(start, &data[(start - b0) as usize..(end - b0) as usize], is_root) == *expected;
        }
        if end - start <= BLOCK_BYTES {
            // A block only partly covered: the range is not block-aligned (refused before).
            return false;
        }
        let (mid, lbase, rbase, own) = Self::split(start, end, base);
        let (l, r) = self.get(own);
        if parent(&l, &r, is_root) != *expected {
            return false;
        }
        (b0 >= mid || self.check((start, mid, false), &l, lbase, b0, data))
            && (b1 <= mid || self.check((mid, end, false), &r, rbase, b0, data))
    }

    /// The hash of node `[start, end)` from the pairs, checking each child pair against its parent's slot; `None`
    /// for a leaf (its hash is only in its parent's pair).
    fn node_hash(
        &self,
        start: u64,
        end: u64,
        is_root: bool,
        base: u64,
    ) -> Option<std::result::Result<ChainingValue, ()>> {
        if end - start <= BLOCK_BYTES {
            return None;
        }
        let (mid, lbase, rbase, own) = Self::split(start, end, base);
        let (l, r) = self.get(own);
        for (child, want) in
            [(self.node_hash(start, mid, false, lbase), l), (self.node_hash(mid, end, false, rbase), r)]
        {
            match child {
                Some(Ok(h)) if h == want => {}
                Some(_) => return Some(Err(())),
                None => {}
            }
        }
        Some(Ok(parent(&l, &r, is_root)))
    }
}

/// Checks a whole outboard of data of `size` bytes against its `root`: its length, and every pair against its
/// parent up to the root. An outboard of data of 16 KiB or less is empty and the data is checked against its hash
/// directly.
pub fn verify_outboard(root: &[u8; 32], size: u64, outboard: &[u8]) -> Result<()> {
    if outboard.len() as u64 != outboard_len(size) {
        return Err(verify_err(format!(
            "outboard of {} bytes for {size} bytes of data ({} expected)",
            outboard.len(),
            outboard_len(size)
        )));
    }
    match Pairs(outboard).node_hash(0, size, true, 0) {
        None => Ok(()),
        Some(Ok(h)) if h == *root => Ok(()),
        Some(_) => Err(verify_err("outboard does not match its root")),
    }
}

/// Checks bytes `[b0, b0 + data.len())` of data of `size` bytes with hash `root` against its outboard (checked or
/// not: every pair used is checked on the way to the root). `b0` must be a multiple of 16 KiB, and the range must end
/// on one or at `size`; pieces (1 MiB grid, SPEC §4) always do.
pub fn check_range(root: &[u8; 32], size: u64, outboard: &[u8], b0: u64, data: &[u8]) -> Result<()> {
    let b1 = b0 + data.len() as u64;
    if outboard.len() as u64 != outboard_len(size) {
        return Err(verify_err("outboard length does not match the size"));
    }
    if b1 > size || (data.is_empty() && size != 0) {
        return Err(invalid(format!("range [{b0}, {b1}) of {size} bytes")));
    }
    if !b0.is_multiple_of(BLOCK_BYTES) || (b1 != size && !b1.is_multiple_of(BLOCK_BYTES)) {
        return Err(invalid(format!("range [{b0}, {b1}) not on 16 KiB blocks")));
    }
    if Pairs(outboard).check((0, size, true), root, 0, b0, data) {
        Ok(())
    } else {
        Err(verify_err(format!("bytes [{b0}, {b1}) do not match the outboard")))
    }
}

/// Checks piece `k` (SPEC §4: bytes `[k·2^20, min(size, (k+1)·2^20))`) of data of `size` bytes with hash `root`
/// against its outboard.
pub fn check_piece(root: &[u8; 32], size: u64, outboard: &[u8], k: u32, data: &[u8]) -> Result<()> {
    let (b0, b1) = crate::pcm::blob_piece(size, k).ok_or_else(|| invalid(format!("no piece {k} in {size} bytes")))?;
    if data.len() as u64 != b1 - b0 {
        return Err(verify_err(format!("piece {k} of {} bytes, {} expected", data.len(), b1 - b0)));
    }
    check_range(root, size, outboard, b0, data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_vectors::{array, hash, load, text, uint};

    fn input(size: u64) -> Vec<u8> {
        (0..size).map(|i| (i % 251) as u8).collect()
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn outboard_vectors() {
        let v = load("outboard.json");
        for c in array(&v["cases"]) {
            let size = uint(&c["size"]);
            let data = input(size);
            let (root, ob) = outboard(&data);
            assert_eq!(root, hash(&c["root"]), "root of {size}");
            assert_eq!(root, *blake3::hash(&data).as_bytes());
            assert_eq!(ob.len() as u64, uint(&c["outboard_len"]), "length of {size}");
            assert_eq!(ob.len() as u64, outboard_len(size));
            assert_eq!(blocks(size), uint(&c["blocks"]));
            assert_eq!(hex(&ob), text(&c["outboard"]), "outboard of {size}");
            assert_eq!(*blake3::hash(&ob).as_bytes(), hash(&c["outboard_blake3"]));
            let mut streamed = Vec::new();
            assert_eq!(outboard_streaming(&data[..], size, &mut streamed).unwrap(), root);
            assert_eq!(streamed, ob);
            verify_outboard(&root, size, &ob).unwrap();
        }
    }

    /// Every piece passes; a flipped byte, a wrong offset, a cut piece and a changed pair do not.
    #[test]
    fn pieces_against_outboards() {
        let piece = crate::pcm::PIECE_LEN;
        for size in [0u64, 1, 16384, 16385, 49152, 82020, 1048576, 1048592, 3 * 1048576 + 5 * 16384 + 7, 5 << 20] {
            let mut data = vec![0u8; size as usize];
            blake3::Hasher::new().update(&size.to_le_bytes()).finalize_xof().fill(&mut data);
            let (root, ob) = outboard(&data);
            verify_outboard(&root, size, &ob).unwrap();
            let n = crate::pcm::piece_count(size);
            for k in 0..n {
                let (b0, b1) = crate::pcm::blob_piece(size, k).unwrap();
                let p = &data[b0 as usize..b1 as usize];
                check_range(&root, size, &ob, b0, p).unwrap_or_else(|e| panic!("{size} piece {k}: {e}"));
                let mut bad = p.to_vec();
                let i = (k as usize * 7919) % bad.len();
                bad[i] ^= 1;
                assert!(check_range(&root, size, &ob, b0, &bad).is_err(), "{size} piece {k} flipped");
                if n > 1 {
                    let other = (k + 1) % n;
                    let (o0, o1) = crate::pcm::blob_piece(size, other).unwrap();
                    if o1 - o0 == b1 - b0 {
                        assert!(check_range(&root, size, &ob, o0, p).is_err(), "{size} piece {k} at {other}");
                    }
                }
                check_piece(&root, size, &ob, k, p).unwrap();
                if p.len() > 16384 {
                    // Correct bytes, but not the whole piece.
                    check_range(&root, size, &ob, b0, &p[..16384]).unwrap();
                    assert!(check_piece(&root, size, &ob, k, &p[..16384]).is_err());
                }
            }
            // Block-sized ranges too.
            let mut b0 = 0;
            while b0 < size {
                let b1 = size.min(b0 + BLOCK_BYTES);
                check_range(&root, size, &ob, b0, &data[b0 as usize..b1 as usize]).unwrap();
                b0 = b1;
            }
            for i in (0..ob.len()).step_by(61) {
                let mut bad = ob.clone();
                bad[i] ^= 0x80;
                assert!(verify_outboard(&root, size, &bad).is_err(), "{size}: pair byte {i}");
                // The piece holding the byte whose pair changed: either it fails, or the pair is not on its path
                // (then the whole outboard check above caught it).
            }
            if size > 0 {
                let mut wrong_root = root;
                wrong_root[0] ^= 1;
                assert!(check_range(&wrong_root, size, &ob, 0, &data[..size.min(piece) as usize]).is_err());
            }
        }
    }
}
