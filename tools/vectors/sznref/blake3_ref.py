"""Pure-Python BLAKE3 (hash mode only), written from the BLAKE3 specification.

Besides the hash, it exposes chaining values of non-root subtrees and parent nodes, which the bao outboard needs.
It is slow (about 1 s per 64 KiB); the generator checks it against the `blake3` package where both apply.
"""

IV = (0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19)
PERM = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
CHUNK_START, CHUNK_END, PARENT, ROOT = 1, 2, 4, 8
BLOCK_LEN, CHUNK_LEN = 64, 1024
M32 = 0xFFFFFFFF


def _rotr(x, n):
    return ((x >> n) | (x << (32 - n))) & M32


def _g(s, a, b, c, d, mx, my):
    s[a] = (s[a] + s[b] + mx) & M32
    s[d] = _rotr(s[d] ^ s[a], 16)
    s[c] = (s[c] + s[d]) & M32
    s[b] = _rotr(s[b] ^ s[c], 12)
    s[a] = (s[a] + s[b] + my) & M32
    s[d] = _rotr(s[d] ^ s[a], 8)
    s[c] = (s[c] + s[d]) & M32
    s[b] = _rotr(s[b] ^ s[c], 7)


def compress(cv, block, counter, block_len, flags):
    """Returns the 16-word state after compressing one 64-byte block."""
    m = [int.from_bytes(block[4 * i:4 * i + 4], "little") for i in range(16)]
    s = list(cv) + list(IV[:4]) + [counter & M32, (counter >> 32) & M32, block_len, flags]
    for r in range(7):
        _g(s, 0, 4, 8, 12, m[0], m[1])
        _g(s, 1, 5, 9, 13, m[2], m[3])
        _g(s, 2, 6, 10, 14, m[4], m[5])
        _g(s, 3, 7, 11, 15, m[6], m[7])
        _g(s, 0, 5, 10, 15, m[8], m[9])
        _g(s, 1, 6, 11, 12, m[10], m[11])
        _g(s, 2, 7, 8, 13, m[12], m[13])
        _g(s, 3, 4, 9, 14, m[14], m[15])
        if r < 6:
            m = [m[PERM[i]] for i in range(16)]
    for i in range(8):
        s[i] ^= s[i + 8]
        s[i + 8] ^= cv[i]
    return s


def _words_to_bytes(words):
    return b"".join(w.to_bytes(4, "little") for w in words)


def _bytes_to_words(b):
    return [int.from_bytes(b[4 * i:4 * i + 4], "little") for i in range(len(b) // 4)]


def chunk_cv(chunk, chunk_index, root):
    """Chaining value (32 bytes) of one chunk of at most 1024 bytes."""
    assert len(chunk) <= CHUNK_LEN
    cv = list(IV)
    blocks = [chunk[i:i + BLOCK_LEN] for i in range(0, len(chunk), BLOCK_LEN)] or [b""]
    for i, block in enumerate(blocks):
        flags = 0
        if i == 0:
            flags |= CHUNK_START
        if i == len(blocks) - 1:
            flags |= CHUNK_END
            if root:
                flags |= ROOT
        padded = block + bytes(BLOCK_LEN - len(block))
        cv = compress(cv, padded, chunk_index, len(block), flags)[:8]
    return _words_to_bytes(cv)


def parent_cv(left, right, root):
    """Chaining value of a parent node with the given child chaining values."""
    flags = PARENT | (ROOT if root else 0)
    return _words_to_bytes(compress(list(IV), left + right, 0, BLOCK_LEN, flags)[:8])


def left_len(n):
    """Bytes in the left subtree of a node covering n > 1024 bytes: the largest power-of-two number of whole chunks
    that leaves at least one byte for the right subtree."""
    assert n > CHUNK_LEN
    full_chunks = (n - 1) // CHUNK_LEN
    return CHUNK_LEN * (1 << (full_chunks.bit_length() - 1))


def subtree_cv(data, first_chunk, root):
    """Chaining value of the subtree holding `data`, whose first chunk has index `first_chunk`."""
    if len(data) <= CHUNK_LEN:
        return chunk_cv(data, first_chunk, root)
    ll = left_len(len(data))
    left = subtree_cv(data[:ll], first_chunk, False)
    right = subtree_cv(data[ll:], first_chunk + ll // CHUNK_LEN, False)
    return parent_cv(left, right, root)


def blake3(data):
    """BLAKE3 hash (32 bytes)."""
    return subtree_cv(bytes(data), 0, True)
