"""Hand-written deterministic CBOR encoder (RFC 8949 §4.2.1 as restricted by SPEC §5).

Accepted Python values: int, bool, bytes, str, list, dict with str keys. Anything else raises. `Raw` inserts bytes
verbatim, so the generator can build the malformed encodings of cbor_reject.json.
"""


class Raw:
    """Pre-encoded CBOR bytes, inserted as they are."""

    def __init__(self, data):
        self.data = bytes(data)


def head(major, n):
    """Initial byte(s) for major type `major` and argument `n`, in shortest form."""
    assert 0 <= n < 2 ** 64
    if n < 24:
        return bytes([major << 5 | n])
    if n < 2 ** 8:
        return bytes([major << 5 | 24]) + n.to_bytes(1, "big")
    if n < 2 ** 16:
        return bytes([major << 5 | 25]) + n.to_bytes(2, "big")
    if n < 2 ** 32:
        return bytes([major << 5 | 26]) + n.to_bytes(4, "big")
    return bytes([major << 5 | 27]) + n.to_bytes(8, "big")


def encode(v, sort=True):
    """Encodes `v`. With sort=False, map keys keep the dict's insertion order (for reject vectors only)."""
    if isinstance(v, Raw):
        return v.data
    if isinstance(v, bool):
        return b"\xf5" if v else b"\xf4"
    if isinstance(v, int):
        return head(0, v) if v >= 0 else head(1, -1 - v)
    if isinstance(v, (bytes, bytearray)):
        return head(2, len(v)) + bytes(v)
    if isinstance(v, str):
        b = v.encode("utf-8")
        return head(3, len(b)) + b
    if isinstance(v, (list, tuple)):
        return head(4, len(v)) + b"".join(encode(x, sort) for x in v)
    if isinstance(v, dict):
        items = []
        for k, x in v.items():
            if not isinstance(k, str):
                raise TypeError("map keys must be text")
            items.append((encode(k), encode(x, sort)))
        if sort:
            items.sort(key=lambda kv: kv[0])
        keys = [k for k, _ in items]
        if len(set(keys)) != len(keys):
            raise ValueError("duplicate key")
        return head(5, len(items)) + b"".join(k + x for k, x in items)
    raise TypeError(f"cannot encode {type(v).__name__}")


def diag(v):
    """RFC 8949 §8 diagnostic notation, for readable vectors."""
    if isinstance(v, Raw):
        return "<raw " + v.data.hex() + ">"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, (bytes, bytearray)):
        return "h'" + bytes(v).hex() + "'"
    if isinstance(v, str):
        out = '"'
        for ch in v:
            if ch in '"\\':
                out += "\\" + ch
            elif ord(ch) < 0x20 or ord(ch) == 0x7F:
                out += "\\u%04x" % ord(ch)
            else:
                out += ch
        return out + '"'
    if isinstance(v, (list, tuple)):
        return "[" + ", ".join(diag(x) for x in v) + "]"
    if isinstance(v, dict):
        items = sorted(v.items(), key=lambda kv: encode(kv[0]))
        return "{" + ", ".join(diag(k) + ": " + diag(x) for k, x in items) + "}"
    raise TypeError(type(v).__name__)
