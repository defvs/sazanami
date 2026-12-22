# Golden vector generator

`gen.py` writes the golden vectors of SPEC Appendix A to `tests/vectors/`. It is an independent reference: nothing
here shares code with the Rust crates, and `crates/szn-vectors/tests/crosscheck.rs` checks every file against
third-party Rust crates (blake3, bao-tree, crc32fast, md-5, ed25519-dalek, bech32, bip39, sha2, ciborium, ICU4X,
symphonia, age, zstd).

## Setup

Python 3.14 or later (`compression.zstd`), in a venv outside the repository:

```
uv venv <scratch>/venv --python 3.14
uv pip install --python <scratch>/venv/bin/python blake3 cryptography numpy
```

(`python -m venv` and `pip install` work as well.) Versions used for the committed vectors: Python 3.14.10, blake3
1.0.11, cryptography 50.0.2, numpy 2.5.5, libzstd 1.6.0.

## Use

```
<scratch>/venv/bin/python tools/vectors/gen.py            # regenerate tests/vectors/*.json
<scratch>/venv/bin/python tools/vectors/gen.py --check    # fail if any file would change
```

A changed vector is a format change: update SPEC.md in the same commit and run the Rust cross-check
(`cargo test -p szn-vectors`).

`check_samples.py <cd dir> [<digital dir>]` checks the reference against real rips read in place (EAC Copy CRC,
AccurateRip, FLAC MD5), using the `flac` command line tool. It prints counts and writes nothing.

## What the reference is made of (`sznref/`)

- `blake3_ref.py`: BLAKE3 in pure Python, including chunk and parent chaining values. `gen.py` hashes with the
  `blake3` package and asserts equality with this module for inputs up to 64 KiB. The outboards (SPEC §4) are built
  from it: for every node above the 16 KiB block level, in post-order, the pair (left CV, right CV), splitting each
  subtree as BLAKE3 does (the left side is the largest power-of-two number of chunks smaller than the subtree).
- `cbor.py`: a hand-written deterministic CBOR encoder (SPEC §5): shortest heads, definite lengths, text keys sorted
  by their encoded bytes, duplicate keys refused; `Raw` splices pre-encoded bytes for the reject vectors; `diag` prints
  RFC 8949 diagnostic notation.
- `bech32m.py`: BIP-350 bech32m from the BIP's reference algorithm, with a strict key decoder (lowercase only, HRP,
  checksum constant, padding, length) giving the reasons used in `keys.json`.
- `bip39.py`: BIP-39 words from the BIP (entropy, then the first ENT/32 bits of its SHA-256 by `hashlib`, as 11-bit
  indices), and the recovery phrase decoder of SPEC §5 (Unicode White_Space, ASCII case, 24 whole words, checks in
  order) giving the reasons used in `phrase.json`. It reads the English list from the crate's copy
  (`crates/szn-model/src/bip39_english.txt`) and asserts its SHA-256; `gen.py` asserts BIP-39's own 256-bit vectors
  (python-mnemonic), copied into it.
- ed25519: the `cryptography` package, with RFC 8032 test keys 1 (root), 2 (device) and 3 (a trusted or blocked key);
  `gen.py` asserts the RFC's test-1 signature of the empty message.
- `audio.py`: the header of `S`, sample packing, zlib CRC-32, crc32_skip_zero and AccurateRip v1/v2 from the SPEC §3
  formulas (each also in numpy for whole albums, asserted equal), and piece bounds.
- `flac.py`: a minimal FLAC writer (STREAMINFO with the MD5, fixed-blocksize frames with VERBATIM subframes, CRC-8 and
  CRC-16), so that the FLAC inputs of `pcm.json` decode to known samples. `flac -t` accepts them.
- Backups (`backup.json`): age v1 written from its specification (C2SP age.md) with `cryptography`'s X25519,
  HKDF-SHA-256, HMAC and ChaCha20-Poly1305, with a fixed ephemeral key, file key and nonce; the X25519 keys from the
  ed25519 ones by RFC 7748's map; zstd by Python's `compression.zstd`. Zstd output may differ between library
  versions, so the cross-check compares the decompressed payload and decrypts the committed file rather than
  re-encrypting.
- `text.py`: the path rules and name mapping (SPEC §10) and the search normalisation (§11) with Python's
  `unicodedata` and `str.casefold`.

## Synthetic audio

Sample values come from a 32-bit LCG: `x ← (1664525·x + 1013904223) mod 2^32`, starting from the seed. Each sample,
in interleaved order, takes the next `x` and keeps its top `bits` bits as a signed value (`(x as i32) >> (32 − bits)`
in Rust; `szn_vectors::lcg_samples`). `cd.json` then zeroes the frames listed in `zero`, `zero_left` and `zero_right`.
