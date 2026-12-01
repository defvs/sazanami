"""BIP-39 words with the English list, for the recovery phrase (SPEC §5), written from BIP-39.

The entropy, then the first ENT/32 bits of its SHA-256, read as 11-bit indices (most significant bit first) into the
word list. The recovery phrase uses the root key's 32-byte seed as the entropy directly: nothing here derives a BIP-39
seed (no PBKDF2, no passphrase).
"""

import hashlib
import os

from .text import WHITE_SPACE

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
LIST_PATH = os.path.join(REPO, "crates", "szn-model", "src", "bip39_english.txt")
# SHA-256 of bip-0039/english.txt in github.com/bitcoin/bips.
LIST_SHA256 = "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
PHRASE_WORDS = 24


def _load_list():
    with open(LIST_PATH, "rb") as f:
        data = f.read()
    assert hashlib.sha256(data).hexdigest() == LIST_SHA256, LIST_PATH
    lines = data.decode("ascii").split("\n")
    assert lines[-1] == "", "ends with a newline"
    words = lines[:-1]
    assert len(words) == 2048 and len(set(words)) == 2048
    return words


WORDS = _load_list()
INDEX = {w: i for i, w in enumerate(WORDS)}


def to_words(entropy):
    """The words of 16 to 32 bytes of entropy (a multiple of 4), lowercase, joined by single spaces."""
    assert len(entropy) % 4 == 0 and 16 <= len(entropy) <= 32
    cs = len(entropy) * 8 // 32
    total = len(entropy) * 8 + cs
    n = int.from_bytes(entropy, "big") << cs | hashlib.sha256(entropy).digest()[0] >> (8 - cs)
    return " ".join(WORDS[n >> (total - 11 * (i + 1)) & 0x7FF] for i in range(total // 11))


class PhraseError(ValueError):
    """A refused phrase: `reason` is "count", "unknown word" or "checksum"; `detail` the count, or the position (from
    1) and word as typed."""

    def __init__(self, reason, **detail):
        super().__init__(reason)
        self.reason = reason
        self.detail = detail


def split(text):
    """Tokens separated by runs of Unicode White_Space."""
    out, cur = [], ""
    for ch in text:
        if ch in WHITE_SPACE:
            if cur:
                out.append(cur)
            cur = ""
        else:
            cur += ch
    if cur:
        out.append(cur)
    return out


def ascii_lower(s):
    return "".join(chr(ord(c) + 32) if "A" <= c <= "Z" else c for c in s)


def from_words(text):
    """The 32-byte seed of a recovery phrase (SPEC §5). Checks, in order: 24 words, each a whole word of the list in
    ASCII lower case, the checksum."""
    tokens = split(text)
    if len(tokens) != PHRASE_WORDS:
        raise PhraseError("count", count=len(tokens))
    n = 0
    for i, t in enumerate(tokens):
        idx = INDEX.get(ascii_lower(t))
        if idx is None:
            raise PhraseError("unknown word", position=i + 1, word=t)
        n = n << 11 | idx
    seed = (n >> 8).to_bytes(32, "big")
    if hashlib.sha256(seed).digest()[0] != n & 0xFF:
        raise PhraseError("checksum")
    return seed
