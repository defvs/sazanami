"""Path rules and name mapping (SPEC §10) and search normalisation (§11)."""

import unicodedata

RESERVED = ({"CON", "PRN", "AUX", "NUL"} | {f"COM{i}" for i in "123456789\u00b9\u00b2\u00b3"}
            | {f"LPT{i}" for i in "123456789\u00b9\u00b2\u00b3"})
FORBIDDEN = set('\\:*?"<>|')
FULLWIDTH = {c: chr(ord(c) + 0xFEE0) for c in '\\:*?"<>|/'}

# Unicode White_Space (PropList.txt), the set Rust's char::is_whitespace uses.
WHITE_SPACE = set(map(chr, [*range(0x09, 0x0E), 0x20, 0x85, 0xA0, 0x1680, *range(0x2000, 0x200B), 0x2028, 0x2029,
                            0x202F, 0x205F, 0x3000]))


def is_control(ch):
    return ord(ch) < 0x20 or ord(ch) == 0x7F


def is_reserved(component):
    """A Windows reserved device name, alone or before the first dot, in any case."""
    return component.split(".", 1)[0].upper() in RESERVED


def component_error(c):
    if c == "":
        return "empty component"
    if c in (".", ".."):
        return "dot component"
    if any(is_control(ch) for ch in c):
        return "control character"
    if any(ch in FORBIDDEN for ch in c):
        return "forbidden character"
    if is_reserved(c):
        return "reserved name"
    if c.endswith(".") or c.endswith(" "):
        return "ends in dot or space"
    if len(c.encode("utf-8")) > 255:
        return "component over 255 bytes"
    return None


def path_error(p):
    """None if `p` is a valid relative path from a record, else the first rule it breaks."""
    if unicodedata.normalize("NFC", p) != p:
        return "not NFC"
    if len(p.encode("utf-8")) > 1024:
        return "path over 1024 bytes"
    for c in p.split("/"):
        e = component_error(c)
        if e:
            return e
    return None


def collision_key(p):
    return unicodedata.normalize("NFC", p).casefold()


def collision_error(paths):
    """None if no two of `paths` are equal and none is a folder of another after NFC and case folding (SPEC §5),
    else the reason."""
    keys = [collision_key(p) for p in paths]
    if len(set(keys)) < len(keys):
        return "paths equal"
    for k in keys:
        parts = k.split("/")
        if any("/".join(parts[:i]) in keys for i in range(1, len(parts))):
            return "path is a folder of another"
    return None


def record_paths_error(discs, files):
    """The release rule of SPEC §5 over all track and file paths: each disc is (layout, [track paths]); the tracks
    of one image disc share their image's path, so each distinct path of an image disc counts once."""
    paths = []
    for layout, tracks in discs:
        if layout == "image":
            paths += list(dict.fromkeys(tracks))
        else:
            paths += tracks
    return collision_error(paths + files)


def map_name(name):
    """Maps one name (a single component) to meet the path rules, in the order SPEC §10 lists."""
    s = "".join(ch for ch in name if not is_control(ch))
    s = unicodedata.normalize("NFC", s)
    s = "".join(FULLWIDTH.get(ch, ch) for ch in s)
    s = truncate(s).rstrip(". ")
    if is_reserved(s):
        base, dot, ext = s.partition(".")
        s = base + "_" + dot + ext
        if len(s.encode("utf-8")) > 255:
            s = truncate(s).rstrip(". ")
    return s or "_"


def truncate(s):
    """`s` cut to at most 255 UTF-8 bytes at a character boundary."""
    return s.encode("utf-8")[:255].decode("utf-8", errors="ignore")


HIRAGANA = range(0x3041, 0x3097)
TILDES = {"\u301c", "\uff5e", "\u2053", "~"}
LONG_VOWELS = {"\u30fc", "\u2015", "\u2014", "\u2010"}
MINUS = "\u2212"


def normalise(text):
    """SPEC §11 search normalisation."""
    s = unicodedata.normalize("NFKC", text)
    s = s.casefold()
    s = "".join(chr(ord(ch) + 0x60) if ord(ch) in HIRAGANA else ch for ch in s)
    s = "".join("~" if ch in TILDES else ch for ch in s)
    s = "".join("\u30fc" if ch in LONG_VOWELS else "-" if ch == MINUS else ch for ch in s)
    out, space = [], False
    for ch in s:
        if ch in WHITE_SPACE:
            space = True
            continue
        if space and out:
            out.append(" ")
        space = False
        out.append(ch)
    return "".join(out)
