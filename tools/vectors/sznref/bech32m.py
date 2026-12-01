"""Reference bech32 / bech32m (BIP-173, BIP-350), written from the BIPs."""

CHARSET = "qpzry9x8gf2tvdw0s3jn54khce6mua7l"
BECH32_CONST = 1
BECH32M_CONST = 0x2BC830A3


def polymod(values):
    gen = (0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3)
    chk = 1
    for v in values:
        b = chk >> 25
        chk = (chk & 0x1FFFFFF) << 5 ^ v
        for i in range(5):
            chk ^= gen[i] if (b >> i) & 1 else 0
    return chk


def hrp_expand(hrp):
    return [ord(x) >> 5 for x in hrp] + [0] + [ord(x) & 31 for x in hrp]


def checksum(hrp, data, const):
    pm = polymod(hrp_expand(hrp) + data + [0] * 6) ^ const
    return [(pm >> 5 * (5 - i)) & 31 for i in range(6)]


def to_5bit(data):
    """8-bit bytes to 5-bit groups, zero-padded at the end."""
    acc, bits, out = 0, 0, []
    for b in data:
        acc = acc << 8 | b
        bits += 8
        while bits >= 5:
            bits -= 5
            out.append((acc >> bits) & 31)
    if bits:
        out.append((acc << (5 - bits)) & 31)
    return out


def from_5bit(groups):
    """5-bit groups to bytes. Returns None if the padding is over 4 bits or not zero."""
    acc, bits, out = 0, 0, []
    for g in groups:
        acc = acc << 5 | g
        bits += 5
        while bits >= 8:
            bits -= 8
            out.append((acc >> bits) & 255)
    if bits >= 5 or (acc & ((1 << bits) - 1)):
        return None
    return bytes(out)


def encode_groups(hrp, groups, const=BECH32M_CONST):
    return hrp + "1" + "".join(CHARSET[g] for g in groups + checksum(hrp, groups, const))


def encode(hrp, data, const=BECH32M_CONST):
    return encode_groups(hrp, to_5bit(data), const)


def decode_key(text, hrp):
    """Strict key decoding as SPEC §1 asks: all lower or all upper case, bech32m checksum, given HRP, 32 bytes, zero
    padding. Returns the key bytes, or raises ValueError naming the first failed rule."""
    if text != text.lower() and text != text.upper():
        raise ValueError("mixed case")
    text = text.lower()
    pos = text.rfind("1")
    if pos < 1:
        raise ValueError("no separator")
    got_hrp, data = text[:pos], text[pos + 1:]
    if any(c not in CHARSET for c in data) or len(data) < 6:
        raise ValueError("bad character")
    groups = [CHARSET.index(c) for c in data]
    pm = polymod(hrp_expand(got_hrp) + groups)
    if pm != BECH32M_CONST:
        raise ValueError("bad checksum" if pm != BECH32_CONST else "bech32 checksum, not bech32m")
    if got_hrp != hrp:
        raise ValueError("wrong hrp")
    key = from_5bit(groups[:-6])
    if key is None:
        raise ValueError("nonzero padding")
    if len(key) != 32:
        raise ValueError("wrong length")
    return key
