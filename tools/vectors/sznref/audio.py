"""Canonical PCM (SPEC §2), CD checksums (§3), pieces (§4) and the synthetic sample generator."""

import struct
import zlib


def s_header(rate, bits, channels):
    """The 16-byte header of the canonical stream S."""
    return b"SZP1" + struct.pack("<IHHI", rate, bits, channels, 0)


def sample_bytes(samples, bits):
    """Interleaved integer samples to the body of S: sign-extended to bits/8 bytes, two's complement, little-endian."""
    width = bits // 8
    lo, hi = -(1 << (bits - 1)), (1 << (bits - 1)) - 1
    out = bytearray()
    for s in samples:
        if not lo <= s <= hi:
            raise ValueError(f"sample {s} out of range for {bits} bits")
        out += (s & ((1 << (8 * width)) - 1)).to_bytes(width, "little")
    return bytes(out)


def lcg_samples(seed, count, bits):
    """The vectors' synthetic noise: x <- (1664525 x + 1013904223) mod 2^32 from x = seed; each sample (interleaved
    order) takes the next x and keeps its top `bits` bits as a signed value."""
    x, out = seed, []
    for _ in range(count):
        x = (1664525 * x + 1013904223) & 0xFFFFFFFF
        v = x >> (32 - bits)
        out.append(v - (1 << bits) if v >= 1 << (bits - 1) else v)
    return out


def apply_zero_ranges(samples, channels, zero, zero_left, zero_right):
    """Sets samples to 0: both channels in `zero` frame ranges, one channel in `zero_left` / `zero_right`."""
    out = list(samples)
    for a, b in zero:
        for f in range(a, b):
            for c in range(channels):
                out[f * channels + c] = 0
    for a, b in zero_left:
        for f in range(a, b):
            out[f * channels] = 0
    for a, b in zero_right:
        for f in range(a, b):
            out[f * channels + 1] = 0
    return out


def crc32(body):
    return zlib.crc32(body) & 0xFFFFFFFF


def crc32_skip_zero(body):
    """CRC32 over the 16-bit samples of `body` whose value is not 0 (SPEC §3)."""
    kept = bytearray()
    for i in range(0, len(body), 2):
        if body[i] or body[i + 1]:
            kept += body[i:i + 2]
    return zlib.crc32(bytes(kept)) & 0xFFFFFFFF


def accuraterip(body, first, last):
    """(ar1, ar2) of a 44100/16/2 track body; `first` / `last`: first or last audio track of the disc."""
    n = len(body) // 4
    lo = 2940 if first else 1
    hi = n - 2940 if last else n
    ar1 = ar2 = 0
    for i in range(lo, hi + 1):
        w = int.from_bytes(body[4 * (i - 1):4 * i], "little")
        p = w * i
        ar1 += p
        ar2 += (p & 0xFFFFFFFF) + (p >> 32)
    return ar1 & 0xFFFFFFFF, ar2 & 0xFFFFFFFF


def accuraterip_np(body, first, last):
    """Same as accuraterip(), with numpy, for whole albums."""
    import numpy as np

    w = np.frombuffer(body, dtype="<u4").astype(np.uint64)
    n = len(w)
    lo = 2940 if first else 1
    hi = n - 2940 if last else n
    i = np.arange(lo, hi + 1, dtype=np.uint64)
    p = w[lo - 1:hi] * i
    lo32 = p & np.uint64(0xFFFFFFFF)
    hi32 = p >> np.uint64(32)
    ar1 = int(lo32.sum(dtype=np.uint64)) & 0xFFFFFFFF
    ar2 = (int(lo32.sum(dtype=np.uint64)) + int(hi32.sum(dtype=np.uint64))) & 0xFFFFFFFF
    return ar1, ar2


def crc32_skip_zero_np(body):
    import numpy as np

    s = np.frombuffer(body, dtype="<i2")
    return zlib.crc32(s[s != 0].tobytes()) & 0xFFFFFFFF


PIECE = 1 << 20


def piece_count(size):
    return (size + PIECE - 1) // PIECE


def piece_bounds(k, frames, fs):
    """(b0, b1, f0, f1) of piece k of a track (SPEC §4)."""
    size = 16 + frames * fs
    b0 = k * PIECE
    b1 = min(size, b0 + PIECE)
    assert b0 < size
    f0 = (max(b0, 16) - 16) // fs
    f1 = -(-(b1 - 16) // fs)
    return b0, b1, f0, f1
