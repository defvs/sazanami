#!/usr/bin/env python3
"""Generates the golden vectors of SPEC Appendix A into tests/vectors/.

Usage (see README.md for the venv): python tools/vectors/gen.py [--out DIR] [--check]

--check regenerates into memory and fails if any file in tests/vectors/ differs.
"""

import argparse
import base64
import hashlib
import hmac
import json
import os
import sys
from compression import zstd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import blake3 as blake3_pkg  # noqa: E402
from cryptography.hazmat.primitives import hashes  # noqa: E402
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey  # noqa: E402
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey  # noqa: E402
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305  # noqa: E402
from cryptography.hazmat.primitives.kdf.hkdf import HKDF  # noqa: E402
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat  # noqa: E402

from sznref import audio, bech32m, bip39, blake3_ref, cbor, flac, text  # noqa: E402
from sznref.cbor import Raw, head  # noqa: E402

ROOT_DIR = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
GENERATOR = "tools/vectors/gen.py"


def b3(data):
    """BLAKE3 with the package, checked against the pure-Python reference for inputs up to 64 KiB."""
    h = blake3_pkg.blake3(data).digest()
    if len(data) <= 65536:
        assert blake3_ref.blake3(data) == h
    return h


def u32le(n):
    return n.to_bytes(4, "little")


# ---------------------------------------------------------------------------------------------------------------- keys

RFC8032 = [
    ("rfc8032-test-1", "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
     "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"),
    ("rfc8032-test-2", "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
     "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"),
    ("rfc8032-test-3", "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
     "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"),
]


class Key:
    def __init__(self, name, seed_hex, pub_hex):
        self.name = name
        self.seed = bytes.fromhex(seed_hex)
        self.sk = Ed25519PrivateKey.from_private_bytes(self.seed)
        self.pub = self.sk.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
        assert self.pub.hex() == pub_hex, name

    def sign(self, msg):
        return self.sk.sign(msg)


KEYS = [Key(*k) for k in RFC8032]
ROOT, DEVICE, OTHER = KEYS
# RFC 8032 section 7.1, test 1: the signature of the empty message.
assert ROOT.sign(b"").hex() == (
    "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")


# ------------------------------------------------------------------------------------------------------------- pcm.json

def pcm_case(name, rate, bits, channels, samples):
    body = audio.sample_bytes(samples, bits)
    s = audio.s_header(rate, bits, channels) + body
    return {
        "name": name, "rate": rate, "bits": bits, "channels": channels,
        "frames": len(samples) // channels, "samples": samples,
        "header": audio.s_header(rate, bits, channels).hex(), "s": s.hex(),
        "pcm_id": b3(s).hex(), "md5": hashlib.md5(body).hexdigest(),
    }


def flac_case(name, rate, bits, channels, seed, frames, block):
    samples = audio.lcg_samples(seed, frames * channels, bits)
    body = audio.sample_bytes(samples, bits)
    data = flac.write_flac(samples, rate, bits, channels, block, body)
    assert flac.streaminfo_md5(data) == hashlib.md5(body).digest()
    s = audio.s_header(rate, bits, channels) + body
    shift = 32 - bits
    return {
        "name": name, "rate": rate, "bits": bits, "channels": channels, "frames": frames,
        "generator": {"seed": seed, "block_size": block},
        "flac": data.hex(),
        "first_samples": samples[:8],
        "first_decoder_i32": [x << shift for x in samples[:8]],
        "s_blake3": b3(s).hex(), "pcm_id": b3(s).hex(), "md5": hashlib.md5(body).hexdigest(),
    }


def gen_pcm():
    return {
        "description": "Canonical stream S (SPEC §2): header bytes, the whole of S, pcm_id = BLAKE3(S), and the MD5 of S "
                       "without its header (what FLAC stores in STREAMINFO). `flac_inputs` are FLAC files with "
                       "VERBATIM subframes whose decoded samples are the LCG noise of README.md; symphonia returns "
                       "their samples shifted left by 32 - bits (`first_decoder_i32`), which must be shifted back.",
        "spec": "§2",
        "generator": GENERATOR,
        "cases": [
            pcm_case("16-bit 44100 Hz stereo", 44100, 16, 2,
                     [0, 0, 1, -1, 32767, -32768, -2, 256, 12345, -12345, -1, 127]),
            pcm_case("24-bit 96000 Hz stereo", 96000, 24, 2,
                     [0, 0, 1, -1, 8388607, -8388608, 0x123456, -0x123456, -2, 65536]),
            pcm_case("16-bit 48000 Hz mono", 48000, 16, 1, [0, 1, -1, 32767, -32768, 1000, -1000]),
        ],
        "flac_inputs": [
            flac_case("24-bit 96000 Hz stereo FLAC", 96000, 24, 2, 24, 600, 256),
            flac_case("16-bit 44100 Hz stereo FLAC", 44100, 16, 2, 16, 600, 256),
        ],
    }


# -------------------------------------------------------------------------------------------------------------- cd.json

DISC3 = [  # (frames, seed, zero, zero_left, zero_right); 13, 9 and 12 sectors of 588 frames
    (7644, 1, [], [], []),
    (5292, 2, [[0, 1000], [4592, 5292]], [[2000, 2100]], [[3000, 3050]]),
    (7056, 3, [], [], []),
]
DISC1 = [(8820, 4, [], [], [])]  # 15 sectors


def cd_track_body(frames, seed, zero, zl, zr):
    samples = audio.lcg_samples(seed, frames * 2, 16)
    samples = audio.apply_zero_ranges(samples, 2, zero, zl, zr)
    return audio.sample_bytes(samples, 16)


def cd_disc(tracks):
    out, image = [], b""
    for idx, (frames, seed, zero, zl, zr) in enumerate(tracks):
        body = cd_track_body(frames, seed, zero, zl, zr)
        first, last = idx == 0, idx == len(tracks) - 1
        ar1, ar2 = audio.accuraterip(body, first, last)
        assert (ar1, ar2) == audio.accuraterip_np(body, first, last)
        assert audio.crc32_skip_zero(body) == audio.crc32_skip_zero_np(body)
        s = audio.s_header(44100, 16, 2) + body
        out.append({
            "n": idx + 1, "frames": frames,
            "generator": {"seed": seed, "zero": zero, "zero_left": zl, "zero_right": zr},
            "body_blake3": b3(body).hex(), "body_first_bytes": body[:16].hex(),
            "zero_samples": sum(1 for i in range(0, len(body), 2) if body[i:i + 2] == b"\0\0"),
            "first_audio": first, "last_audio": last,
            "pcm_id": b3(s).hex(),
            "crc32": audio.crc32(body), "crc32_skip_zero": audio.crc32_skip_zero(body),
            "ar1": ar1, "ar2": ar2,
        })
        image += body
    return {"tracks": out, "image_crc32": audio.crc32(image), "image_crc32_skip_zero": audio.crc32_skip_zero(image)}


def gen_cd():
    return {
        "description": "CD checksums (SPEC §3) of synthetic 44100/16/2 discs. Each track body (S without its header) "
                       "is LCG noise from `generator.seed` (README.md), then frames in `zero` ranges [a, b) get both "
                       "samples set to 0, frames in `zero_left` / `zero_right` only the left / right sample. "
                       "`body_blake3` checks the generated bytes. The AccurateRip values use the track's position "
                       "(`first_audio`, `last_audio`). `image_*` are over the tracks' bodies concatenated.",
        "spec": "§3",
        "generator": GENERATOR,
        "discs": [
            dict(name="3-track disc (first, middle with zero samples, last)", **cd_disc(DISC3)),
            dict(name="1-track disc (first and last)", **cd_disc(DISC1)),
        ],
    }


# ------------------------------------------------------------------------------------------------------------- toc.json

def toc_id(tracks, leadout):
    b = b"SZT1" + bytes([len(tracks)])
    for n, lba, is_audio in tracks:
        b += bytes([n]) + u32le(lba) + bytes([1 if is_audio else 0])
    b += u32le(leadout)
    return b, b3(b)


def toc_case(name, tracks, leadout):
    hashed, tid = toc_id(tracks, leadout)
    audio_ns = [n for n, _, a in tracks if a]
    return {
        "name": name, "toc": [{"n": n, "lba": lba, "audio": a} for n, lba, a in tracks], "leadout": leadout,
        "first_audio": min(audio_ns), "last_audio": max(audio_ns),
        "hashed": hashed.hex(), "toc_id": tid.hex(),
    }


SYNTH_TOC = ([(1, 0, True), (2, 13, True), (3, 22, True)], 34)


def gen_toc():
    return {
        "description": "toc_id (SPEC §3) = BLAKE3(`hashed`). The first TOC is the 3-track disc of cd.json.",
        "spec": "§3",
        "generator": GENERATOR,
        "cases": [
            toc_case("3-track audio CD (the disc of cd.json)", *SYNTH_TOC),
            toc_case("3-track audio CD", [(1, 0, True), (2, 21503, True), (3, 44125, True)], 70000),
            toc_case("enhanced CD (data track last)",
                     [(1, 0, True), (2, 18000, True), (3, 36000, True), (4, 60000, False)], 90000),
            toc_case("mixed-mode CD (data track first)", [(1, 0, False), (2, 20000, True), (3, 40000, True)], 65000),
        ],
    }


# --------------------------------------------------------------------------------------------------------- version.json

def version_id(pcm_ids):
    b = b"SZV1" + u32le(len(pcm_ids)) + b"".join(pcm_ids)
    return b, b3(b)


def test_pcm_id(disc, n):
    return b3(f"szn test track {disc}.{n}".encode())


def gen_version():
    discs = [(1, [0, 1, 2, 3]), (2, [1, 2])]
    listed = [{"disc": d, "n": n, "pcm_id": test_pcm_id(d, n).hex()} for d, ns in discs for n in ns]
    included = [test_pcm_id(d, n) for d, ns in discs for n in ns if n != 0]
    hashed, vid = version_id(included)
    single = [test_pcm_id(d, n) for d, ns in discs for n in ns if n != 0]
    hashed1, vid1 = version_id(single)
    return {
        "description": "version_id (SPEC §4) = BLAKE3(`hashed`): the tracks of all discs in (disc, track) order, "
                       "track 0 left out. The test pcm_ids are BLAKE3(\"szn test track <disc>.<n>\"). The second "
                       "case holds the same tracks on one disc: disc boundaries are not hashed, so the ID is equal.",
        "spec": "§4",
        "generator": GENERATOR,
        "cases": [
            {"name": "2-disc record with a track 0 on disc 1", "tracks": listed,
             "hashed": hashed.hex(), "version_id": vid.hex()},
            {"name": "the same tracks on one disc, without track 0",
             "tracks": [{"disc": 1, "n": i + 1, "pcm_id": p.hex()} for i, p in enumerate(single)],
             "hashed": hashed1.hex(), "version_id": vid1.hex()},
        ],
    }


# ------------------------------------------------------------------------------------------------------------- dht.json

def gen_dht(version_vec, toc_vec):
    vid = bytes.fromhex(version_vec["cases"][0]["version_id"])
    tid = bytes.fromhex(toc_vec["cases"][0]["toc_id"])
    cases = []
    for ns, ident, note in [("szn/v1/version", vid, "version_id of version.json case 1"),
                            ("szn/v1/toc", tid, "toc_id of toc.json case 1"),
                            ("szn/v1/feed", ROOT.pub, "author key rfc8032-test-1"),
                            ("szn/v1/mirror", b"", "no id")]:
        cases.append({"namespace": ns, "id": ident.hex(), "id_is": note, "key": b3(ns.encode() + ident).hex()})
    return {"description": "DHT provider record keys (SPEC §8) = BLAKE3(namespace || id).", "spec": "§8",
            "generator": GENERATOR, "cases": cases}


# ------------------------------------------------------------------------------------------------------------ keys.json

def gen_keys():
    valid = []
    for k in KEYS:
        szn = bech32m.encode("szn", k.pub)
        szd = bech32m.encode("szd", k.pub)
        assert len(szn) == 62 and bech32m.decode_key(szn, "szn") == k.pub and bech32m.decode_key(szd, "szd") == k.pub
        valid.append({"name": k.name, "seed": k.seed.hex(), "public": k.pub.hex(), "szn": szn, "szd": szd,
                      "fingerprint": szn[4:20], "device_fingerprint": szd[4:20]})
    good = valid[0]["szn"]
    pub = KEYS[0].pub
    flipped = good[:-1] + ("q" if good[-1] != "q" else "p")
    mixed = good[:10] + good[10].upper() + good[11:]
    if mixed == good:
        mixed = good[:12] + good[12].upper() + good[13:]
    groups = bech32m.to_5bit(pub)
    pad = groups[:-1] + [groups[-1] | 1]  # the last group's low 4 bits are padding
    invalid = [
        ("bad checksum", flipped, "szn"),
        ("mixed case", mixed, "szn"),
        ("wrong hrp", bech32m.encode("szx", pub), "szn"),
        ("device key where an identity key is expected", valid[0]["szd"], "szn"),
        ("identity key where a device key is expected", good, "szd"),
        ("bech32 checksum, not bech32m", bech32m.encode("szn", pub, bech32m.BECH32_CONST), "szn"),
        ("31 bytes", bech32m.encode("szn", pub[:31]), "szn"),
        ("33 bytes", bech32m.encode("szn", pub + b"\0"), "szn"),
        ("nonzero padding bits", bech32m.encode_groups("szn", pad), "szn"),
        ("character outside the charset", good[:20] + "b" + good[21:], "szn"),
        ("no separator", good.replace("1", "", 1), "szn"),
        ("empty", "", "szn"),
    ]
    accepted = []
    for name, s, hrp, k in [("identity key in upper case", valid[0]["szn"].upper(), "szn", KEYS[0]),
                            ("device key in upper case", valid[1]["szd"].upper(), "szd", KEYS[1])]:
        assert bech32m.decode_key(s, hrp) == k.pub
        accepted.append({"name": name, "text": s, "expected_hrp": hrp, "public": k.pub.hex()})
    inv = []
    for name, s, hrp in invalid:
        try:
            bech32m.decode_key(s, hrp)
            raise AssertionError("accepted " + name)
        except ValueError as e:
            inv.append({"name": name, "text": s, "expected_hrp": hrp, "reason": str(e)})
    return {
        "description": "Key text (SPEC §1): bech32m of the 32-byte ed25519 public key, HRP szn (identity) or szd "
                       "(device). The fingerprint is the 16 data characters after `szn1` (`szd1` for devices). "
                       "`accepted` strings (all upper case, as BIP-350 allows) decode to `public`; `invalid` strings must be "
                       "rejected by a decoder expecting `expected_hrp`.",
        "spec": "§1",
        "generator": GENERATOR,
        "valid": valid,
        "accepted": accepted,
        "invalid": inv,
    }


# ---------------------------------------------------------------------------------------------------------- phrase.json

# The 256-bit English vectors of BIP-39's reference implementation (github.com/trezor/python-mnemonic, vectors.json):
# entropy, words.
BIP39_STANDARD = [
    ("0000000000000000000000000000000000000000000000000000000000000000",
     "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon "
     "abandon abandon abandon abandon abandon abandon abandon abandon abandon art"),
    ("7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f",
     "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner "
     "thank year wave sausage worth title"),
    ("8080808080808080808080808080808080808080808080808080808080808080",
     "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid "
     "letter advice cage absurd amount doctor acoustic bless"),
    ("ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
     "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote"),
    ("68a79eaca2324873eacc50cb9c6eca8cc68ea5d936f98787c60c7ebc74e6ce7c",
     "hamster diagram private dutch cause delay private meat slide toddler razor book happy fancy gospel tennis maple "
     "dilemma loan word shrug inflict delay length"),
    ("9f6a2878b2520799a44ef18bc7df394e7061a224d2c33cd015b157d746869863",
     "panda eyebrow bullet gorilla call smoke muffin taste mesh discover soft ostrich alcohol speed nation flash "
     "devote level hobby quick inner drive ghost inside"),
    ("066dca1a2bb7e8a1db2832148ce9933eea0f3ac9548d793112d9a95c9407efad",
     "all hour make first leader extend hole alien behind guard gospel lava path output census museum junior mass "
     "reopen famous sing advance salt reform"),
    ("f585c11aec520db57dd353c69554b21a89b20fb0650966fa0a9d6f74fd989d8f",
     "void come effort suffer camp survey warrior heavy shoot primary clutch crush open amazing screen patrol group "
     "space point ten exist slush involve unfold"),
]


def gen_phrase():
    standard = []
    for entropy, words in BIP39_STANDARD:
        e = bytes.fromhex(entropy)
        assert len(e) == 32 and bip39.to_words(e) == words and bip39.from_words(words) == e
        standard.append({"entropy": entropy, "words": words})
    keys = []
    for k in KEYS:
        words = bip39.to_words(k.seed)
        assert len(words.split(" ")) == bip39.PHRASE_WORDS and bip39.from_words(words) == k.seed
        szn = bech32m.encode("szn", k.pub)
        keys.append({"name": k.name, "words": words, "seed": k.seed.hex(), "public": k.pub.hex(), "szn": szn,
                     "fingerprint": szn[4:20]})
    w1 = keys[0]["words"].split(" ")
    w2 = keys[1]["words"].split(" ")
    accepted = [
        ("upper case", " ".join(w1).upper(), KEYS[0]),
        ("each word capitalised", " ".join(x.capitalize() for x in w1), KEYS[0]),
        ("mixed case within words",
         "".join(c.upper() if i % 3 == 0 else c for i, c in enumerate(" ".join(w2))), KEYS[1]),
        ("tabs, newlines and extra spaces",
         "  " + "\n".join("\t".join(w1[i:i + 4]) + "   " for i in range(0, 24, 4)) + "\n\n", KEYS[0]),
        ("Windows line ends, six words a line", "\r\n".join(" ".join(w2[i:i + 6]) for i in range(0, 24, 6)) + "\r\n",
         KEYS[1]),
        ("no-break and ideographic spaces", "\u00a0".join(w1[:12]) + "\u3000" + "\u3000".join(w1[12:]), KEYS[0]),
    ]
    acc = []
    for name, s, k in accepted:
        assert bip39.from_words(s) == k.seed, name
        acc.append({"name": name, "text": s, "seed": k.seed.hex()})
    prefix_at = next(i for i, x in enumerate(w1) if len(x) > 4)
    assert w1[prefix_at][:4] not in bip39.INDEX
    last = bip39.WORDS[(bip39.INDEX[w1[23]] + 1) % 2048]
    assert w1[0] != w1[1] and "abandom" not in bip39.INDEX
    invalid = [
        ("23 words", " ".join(w1[:23])),
        ("25 words", " ".join(w1 + w1[:1])),
        ("empty", ""),
        ("only whitespace", " \t\n"),
        ("numbered words", " ".join(f"{i + 1}. {x}" for i, x in enumerate(w1))),
        ("unknown word", " ".join(w1[:6] + ["abandom"] + w1[7:])),
        ("4-letter prefix", " ".join(w1[:prefix_at] + [w1[prefix_at][:4]] + w1[prefix_at + 1:])),
        ("last word changed", " ".join(w1[:23] + [last])),
        ("first two words swapped", " ".join([w1[1], w1[0]] + w1[2:])),
    ]
    inv = []
    for name, s in invalid:
        try:
            bip39.from_words(s)
            raise AssertionError("accepted " + name)
        except bip39.PhraseError as e:
            inv.append({"name": name, "text": s, "reason": e.reason, **e.detail})
    return {
        "description": "Recovery phrase of a root key (SPEC §5): the 32-byte ed25519 seed is the BIP-39 entropy; its "
                       "264 bits with the checksum (the first byte of SHA-256 of the seed) are 24 indices of 11 bits "
                       "into the BIP-39 English list (`word_list`). `standard` are BIP-39's own 256-bit English "
                       "vectors; `keys` are the RFC 8032 test keys of keys.json: words, seed, public key, `szn` text "
                       "and fingerprint. `accepted` texts (words split on Unicode White_Space, ASCII case ignored) "
                       "decode to `seed`. `invalid` texts must be refused; `reason` is the first check that fails, in "
                       "this order: `count` (not 24 words; `count` is the number found), `unknown word` (the first one: "
                       "`position` from 1, `word` as typed), `checksum`.",
        "spec": "§5",
        "generator": GENERATOR,
        "word_list": {"file": "crates/szn-model/src/bip39_english.txt", "words": len(bip39.WORDS),
                      "sha256": bip39.LIST_SHA256},
        "standard": standard,
        "keys": keys,
        "accepted": acc,
        "invalid": inv,
    }


# ------------------------------------------------------------------------------------------------------------ entries

T0 = 1796126400000  # 2026-12-01T12:00:00Z


def entry_value(typ, body, ts, signer):
    return {"v": 1, "author": ROOT.pub, "signer": signer.pub, "ts": ts, "type": typ, "body": body}


def sign_entry(entry_bytes, signer):
    return signer.sign(b"SZE1" + entry_bytes)


def wire(entry_bytes, sig):
    return cbor.encode([entry_bytes, sig])


def entry_case(name, typ, body, ts, signer):
    value = entry_value(typ, body, ts, signer)
    eb = cbor.encode(value)
    assert len(eb) <= 256 * 1024
    sig = sign_entry(eb, signer)
    return {
        "name": name, "type": typ, "signer": "root" if signer is ROOT else "device",
        "diag": cbor.diag(value),
        "entry_bytes": eb.hex(), "entry_id": b3(eb).hex(), "sig": sig.hex(), "wire": wire(eb, sig).hex(),
    }


def blob(name, data, blobs):
    h = b3(data)
    blobs.append({"name": name, "bytes": data.hex(), "blake3": h.hex(), "size": len(data)})
    return h, len(data)


def gen_entries(cd_vec, toc_vec):
    blobs = []
    folder = "[2026.08.29] [テストサークル] [TEST-0001] テストアルバム"
    titles = ["一曲目", "二曲目", "三曲目"]
    paths = [f"{i + 1:02d}. {t}.flac" for i, t in enumerate(titles)]
    log = ("﻿Exact Audio Copy V1.6 from 23. October 2020\r\n\r\n"
           "EAC extraction logfile from 29. August 2026, 12:00\r\n\r\nテストサークル / テストアルバム\r\n").encode("utf-16-le")
    cue = ('PERFORMER "テストサークル"\r\nTITLE "テストアルバム"\r\nFILE "01. 一曲目.wav" WAVE\r\n'
           '  TRACK 01 AUDIO\r\n    INDEX 01 00:00:00\r\n').encode("cp932")
    m3u = "".join(p + "\r\n" for p in paths).encode("utf-8")
    cover = b"\xff\xd8\xff\xe0 placeholder bytes, not an image \xff\xd9"
    scan = b"\xff\xd8\xff\xe0 placeholder scan \xff\xd9"
    thumb = b"\xff\xd8\xff\xe0 placeholder thumbnail \xff\xd9"
    log_h, log_n = blob("log", log, blobs)
    cue_h, cue_n = blob("cue", cue, blobs)
    m3u_h, m3u_n = blob("playlist", m3u, blobs)
    cover_h, cover_n = blob("cover", cover, blobs)
    scan_h, scan_n = blob("scan", scan, blobs)
    thumb_h, thumb_n = blob("thumb", thumb, blobs)
    tags = {"v": 1, "files": []}
    for i, (t, p) in enumerate(zip(titles, paths)):
        tags["files"].append({
            "path": p,
            "vendor": b"reference libFLAC 1.3.3 20190804",
            "comments": [f"TITLE={t}".encode(), "ARTIST=テストサークル".encode(), "ALBUM=テストアルバム".encode(),
                         f"TRACKNUMBER={i + 1}".encode(), "COMMENT=".encode() + "シフトJIS".encode("cp932"),
                         b"NO EQUALS SIGN"],
            "pictures": [{"type": 3, "mime": "image/jpeg", "desc": b"", "width": 0, "height": 0, "depth": 0,
                          "colors": 0, "blob": cover_h}],
        })
    tags_bytes = cbor.encode(tags)
    tags_h, tags_n = blob("tags snapshot (CBOR)", tags_bytes, blobs)
    blobs[-1]["diag"] = cbor.diag(tags)

    disc = cd_vec["discs"][0]
    toc = toc_vec["cases"][0]
    tracks = []
    for i, t in enumerate(disc["tracks"]):
        tracks.append({
            "n": t["n"], "pcm_id": bytes.fromhex(t["pcm_id"]), "rate": 44100, "bits": 16, "channels": 2,
            "frames": t["frames"], "title": titles[i], "artist": "テストサークル", "path": paths[i],
            "orig": {"size": 1000000 + i, "blake3": b3(f"original file {i + 1}".encode())},
            "crc32": t["crc32"], "crc32_skip_zero": t["crc32_skip_zero"], "ar1": t["ar1"], "ar2": t["ar2"],
        })
    release_cd = {
        "kind": "cd", "folder": folder, "container": {"zip": folder + ".zip", "root": folder},
        "title": "テストアルバム", "artist": "テストサークル", "title_latin": "Test Album",
        "artist_latin": "Test Circle", "catalog": "TEST-0001", "event": "C108", "date": "2026-08-29",
        "ids": {"vgmdb": "123456"}, "claimed_ripper": "ripper",
        "discs": [{
            "n": 1,
            "cd": {"toc": [{"n": x["n"], "lba": x["lba"], "audio": x["audio"]} for x in toc["toc"]],
                   "leadout": toc["leadout"], "layout": "tracks", "software": "Exact Audio Copy V1.6",
                   "drive": "TEST DRIVE", "read_offset": -472, "gap_mode": "Appended to previous track"},
            "tracks": tracks,
        }],
        "files": [
            {"path": "TEST-0001.log", "role": "log", "blob": log_h, "size": log_n},
            {"path": "TEST-0001.cue", "role": "cue", "blob": cue_h, "size": cue_n},
            {"path": "TEST-0001.m3u", "role": "playlist", "blob": m3u_h, "size": m3u_n},
            {"path": "Cover.jpg", "role": "cover", "blob": cover_h, "size": cover_n},
            {"path": "Scans/Back.jpg", "role": "scan", "blob": scan_h, "size": scan_n},
            {"role": "tags", "blob": tags_h, "size": tags_n},
            {"role": "thumb", "blob": thumb_h, "size": thumb_n},
        ],
    }
    cd_version = version_id([bytes.fromhex(t["pcm_id"]) for t in disc["tracks"]])[1]

    dig_tracks, dig_pcm = [], []
    for i in range(2):
        frames = 480 + i
        body = audio.sample_bytes(audio.lcg_samples(100 + i, frames * 2, 24), 24)
        pid = b3(audio.s_header(48000, 24, 2) + body)
        dig_pcm.append(pid)
        dig_tracks.append({"n": i + 1, "pcm_id": pid, "rate": 48000, "bits": 24, "channels": 2, "frames": frames,
                           "title": f"Track {i + 1}", "path": f"Test Artist - Digital Album - 0{i + 1} Track {i + 1}.flac",
                           "orig": {"size": 2000000 + i, "blake3": b3(f"store file {i + 1}".encode())}})
    png_h, png_n = blob("digital cover", b"\x89PNG\r\n\x1a\n placeholder bytes", blobs)
    release_digital = {
        "kind": "digital", "folder": "Test Artist - Digital Album",
        "container": {"zip": "Test Artist - Digital Album.zip"},
        "title": "Digital Album", "artist": "Test Artist", "date": "2026-10",
        "digital": {"store": "Bandcamp", "url": "https://example.bandcamp.com/album/digital-album",
                    "as_downloaded": True},
        "discs": [{"n": 1, "tracks": dig_tracks}],
        "files": [{"path": "cover.png", "role": "cover", "blob": png_h, "size": png_n}],
    }
    dig_version = version_id(dig_pcm)[1]

    entries = []
    entries.append(entry_case("device", "device", {"key": DEVICE.pub}, T0, ROOT))
    entries.append(entry_case("device with a label", "device", {"key": DEVICE.pub, "label": "desktop"}, T0 + 1, ROOT))
    entries.append(entry_case("profile", "profile", {"name": "テスト", "about": "Synthetic test identity"},
                              T0 + 2, DEVICE))
    entries.append(entry_case("release (cd)", "release", release_cd, T0 + 3, DEVICE))
    cd_id = bytes.fromhex(entries[-1]["entry_id"])
    entries.append(entry_case("release (digital)", "release", release_digital, T0 + 4, DEVICE))
    dig_id = bytes.fromhex(entries[-1]["entry_id"])
    entries.append(entry_case("trust", "trust", {"key": OTHER.pub, "note": "Good rips"}, T0 + 5, DEVICE))
    trust_id = bytes.fromhex(entries[-1]["entry_id"])
    entries.append(entry_case("untrust", "untrust", {"key": OTHER.pub}, T0 + 6, DEVICE))
    entries.append(entry_case("block", "block", {"key": OTHER.pub, "reason": "spam"}, T0 + 7, DEVICE))
    entries.append(entry_case("unblock", "unblock", {"key": OTHER.pub}, T0 + 8, DEVICE))
    entries.append(entry_case("note (metadata)", "note", {
        "target": {"entry": cd_id}, "kind": "metadata", "text": "Catalog number was a typo",
        "fields": {"ALBUM": "テストアルバム (改訂)", "CATALOGNUMBER": ""}}, T0 + 9, DEVICE))
    note_id = bytes.fromhex(entries[-1]["entry_id"])
    entries.append(entry_case("note (same_release)", "note", {
        "target": {"version": cd_version}, "kind": "same_release", "other": {"version": dig_version}},
        T0 + 10, DEVICE))
    entries.append(entry_case("retract", "retract", {"entry": trust_id}, T0 + 11, DEVICE))
    entries.append(entry_case("revoke (keep)", "revoke", {"key": DEVICE.pub, "keep": [cd_id, note_id]}, T0 + 12,
                              ROOT))
    keep_h, _ = blob("keep list (CBOR)", cbor.encode([dig_id]), blobs)
    blobs[-1]["diag"] = cbor.diag([dig_id])
    entries.append(entry_case("revoke (keep_blob)", "revoke", {"key": DEVICE.pub, "keep_blob": keep_h}, T0 + 13,
                              ROOT))
    return {
        "description": "Signed entries (SPEC §5). Author (root) = RFC 8032 test key 1, device = test key 2, "
                       "trusted/blocked key = test key 3. entry_bytes is the deterministic CBOR of `diag`; "
                       "sig = ed25519 by the signer over \"SZE1\" || entry_bytes; entry_id = BLAKE3(entry_bytes); "
                       "wire = CBOR [entry_bytes, sig]. `blobs` holds the bytes every hash in the entries names "
                       "(placeholder bytes for images). Every entry here is valid.",
        "spec": "§5",
        "generator": GENERATOR,
        "keys": {"root": ROOT.pub.hex(), "device": DEVICE.pub.hex(), "other": OTHER.pub.hex()},
        "entries": entries,
        "blobs": blobs,
    }


# -------------------------------------------------------------------------------------------------------------- groups.json

def group_case(name, typ, body, ts, signer, group):
    value = entry_value(typ, body, ts, signer)
    if group is not None:
        value["group"] = group
    eb = cbor.encode(value)
    sig = sign_entry(eb, signer)
    return {
        "name": name, "type": typ, "signer": "root" if signer is ROOT else "device",
        "group": group.hex() if group is not None else None,
        "diag": cbor.diag(value),
        "entry_bytes": eb.hex(), "entry_id": b3(eb).hex(), "sig": sig.hex(), "wire": wire(eb, sig).hex(),
    }


def base64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


# A libp2p peer ID of an ed25519 key: the identity multihash (0x00, length 36) of the protobuf public key
# (type 1 = Ed25519, data = 32 bytes).
def peer_id(pub):
    return bytes([0x00, 0x24, 0x08, 0x01, 0x12, 0x20]) + pub


# Multiaddrs: /ip4/<a>/tcp/<port> and /ip4/<a>/udp/<port>/quic-v1.
def ma_tcp(ip, port):
    return bytes([0x04]) + bytes(ip) + bytes([0x06]) + port.to_bytes(2, "big")


def ma_quic(ip, port):
    return bytes([0x04]) + bytes(ip) + bytes([0x91, 0x02]) + port.to_bytes(2, "big") + bytes([0xcc, 0x03])


def gen_groups():
    entries = []
    charter = group_case("group (charter)", "group",
                         {"name": "テストバンド", "nonce": bytes(range(16))}, T0, DEVICE, None)
    entries.append(charter)
    g = bytes.fromhex(charter["entry_id"])
    entries.append(group_case("member", "member", {"key": OTHER.pub, "name": "Alice"}, T0 + 1, DEVICE, g))
    entries.append(group_case("member without a name", "member", {"key": OTHER.pub}, T0 + 2, DEVICE, g))
    entries.append(group_case("unmember", "unmember", {"key": OTHER.pub}, T0 + 3, DEVICE, g))
    node = peer_id(b3(b"founder's group node key"))
    addrs = [ma_tcp([192, 0, 2, 1], 41641), ma_quic([192, 0, 2, 1], 41641), ma_tcp([127, 0, 0, 1], 41641)]
    entries.append(group_case("peer", "peer", {"peer": node, "addrs": addrs, "name": "テスト"}, T0 + 4, DEVICE, g))
    entries.append(group_case("peer without addresses or name", "peer", {"peer": node}, T0 + 5, DEVICE, g))
    pid = b3(audio.s_header(48000, 24, 2) + audio.sample_bytes(audio.lcg_samples(300, 960, 24), 24))
    release = {
        "kind": "digital", "folder": "Group Album", "title": "Group Album", "artist": "Test Artist",
        "digital": {"store": "Bandcamp", "as_downloaded": True},
        "discs": [{"n": 1, "tracks": [{"n": 1, "pcm_id": pid, "rate": 48000, "bits": 24, "channels": 2,
                                       "frames": 480, "title": "Track 1", "path": "01 Track 1.flac"}]}],
        "files": [],
    }
    entries.append(group_case("release in the group", "release", release, T0 + 6, DEVICE, g))
    rel_id = bytes.fromhex(entries[-1]["entry_id"])
    entries.append(group_case("note in the group", "note", {
        "target": {"entry": rel_id}, "kind": "comment", "text": "For the band only"}, T0 + 7, DEVICE, g))
    note_id = bytes.fromhex(entries[-1]["entry_id"])
    entries.append(group_case("retract in the group", "retract", {"entry": note_id}, T0 + 8, DEVICE, g))

    token = bytes(range(0xa0, 0xb0))
    invite = {
        "v": 1, "group": g, "name": "テストバンド", "founder": ROOT.pub, "peer": node, "addrs": addrs,
        "token": token, "expires": T0 + 7 * 24 * 3600 * 1000,
    }
    ib = cbor.encode(invite)
    data = base64url(ib)
    return {
        "description": "Entries of a private group (SPEC §13), as in entries.json: founder (author) = RFC 8032 test "
                       "key 1, signed by its device (test key 2); the member = test key 3. `group` is the hex of "
                       "the entry's `group` field (null for the charter, whose own entry_id is the group's ID). "
                       "`peer` holds a libp2p peer ID (identity multihash of an ed25519 key) and multiaddrs as "
                       "bytes. `invite`: the invite map of an invite link, its deterministic CBOR, the unpadded "
                       "base64url of that, the link, and the invite's ID (the first 8 bytes of BLAKE3 of the "
                       "token). Every entry here is valid.",
        "spec": "§13",
        "generator": GENERATOR,
        "keys": {"root": ROOT.pub.hex(), "device": DEVICE.pub.hex(), "other": OTHER.pub.hex()},
        "group": g.hex(),
        "entries": entries,
        "invite": {
            "diag": cbor.diag(invite), "cbor": ib.hex(), "data": data, "link": "sazanami://join/" + data,
            "id": b3(token)[:8].hex(),
        },
    }


# ------------------------------------------------------------------------------------------------------------ backup.json

P25519 = 2 ** 255 - 19


def x25519_public_of_ed25519(pub):
    """RFC 7748 §4.1: the Montgomery u of an Edwards point, from its y (the low 255 bits of the encoding)."""
    y = int.from_bytes(pub, "little") & ((1 << 255) - 1)
    return ((1 + y) * pow(1 - y, P25519 - 2, P25519) % P25519).to_bytes(32, "little")


def x25519_secret_of_seed(seed):
    """The ed25519 secret scalar before clamping: the first half of SHA-512 of the seed (X25519 clamps it)."""
    return hashlib.sha512(seed).digest()[:32]


def x25519_public(secret):
    return X25519PrivateKey.from_private_bytes(secret).public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)


def b64_unpadded(data):
    return base64.b64encode(data).rstrip(b"=")


def hkdf_sha256(ikm, salt, info):
    return HKDF(algorithm=hashes.SHA256(), length=32, salt=salt, info=info).derive(ikm)


def age_encrypt(plaintext, recipient, eph_secret, file_key, nonce):
    """age v1 (age-encryption.org/v1), binary, one X25519 stanza; the random values given."""
    eph = X25519PrivateKey.from_private_bytes(eph_secret)
    share = x25519_public(eph_secret)
    shared = eph.exchange(X25519PublicKey.from_public_bytes(recipient))
    wrap_key = hkdf_sha256(shared, share + recipient, b"age-encryption.org/v1/X25519")
    body = b64_unpadded(ChaCha20Poly1305(wrap_key).encrypt(bytes(12), file_key, None))
    lines = [body[i:i + 64] for i in range(0, len(body), 64)]
    if not lines or len(lines[-1]) == 64:
        lines.append(b"")
    header = b"age-encryption.org/v1\n-> X25519 " + b64_unpadded(share) + b"\n" + b"".join(x + b"\n" for x in lines)
    header += b"---"
    mac = hmac.new(hkdf_sha256(file_key, b"", b"header"), header, hashlib.sha256).digest()
    out = header + b" " + b64_unpadded(mac) + b"\n" + nonce
    key = hkdf_sha256(file_key, nonce, b"payload")
    chunks = [plaintext[i:i + 65536] for i in range(0, len(plaintext), 65536)] or [b""]
    for n, chunk in enumerate(chunks):
        flag = b"\x01" if n == len(chunks) - 1 else b"\x00"
        out += ChaCha20Poly1305(key).encrypt(n.to_bytes(11, "big") + flag, chunk, None)
    return out


def seal_backup(value, device):
    payload = zstd.compress(cbor.encode(value), level=9)
    assert zstd.decompress(payload) == cbor.encode(value)
    sealed = cbor.encode({"payload": payload, "signer": device.pub, "sig": device.sign(b"SZB1" + payload)})
    return payload, sealed


def gen_backup():
    secret = x25519_secret_of_seed(ROOT.seed)
    recipient = x25519_public_of_ed25519(ROOT.pub)
    assert x25519_public(secret) == recipient
    followed = []
    for n in (1, 2):
        sk = Ed25519PrivateKey.from_private_bytes(b3(b"backup vector followed %d" % n))
        followed.append(sk.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw))
    groups = gen_groups()
    gid = bytes.fromhex(groups["group"])
    charter = groups["entries"][0]
    invite = bytes.fromhex(groups["invite"]["cbor"])
    device = entry_case("device", "device", {"key": DEVICE.pub}, T0, ROOT)
    blob_bytes = "テストアルバム\r\n".encode("utf-8")
    band = "/home/user/Music/Band"
    value = {
        "v": 1, "made": T0 + 3600 * 1000, "app": "0.1.0", "platform": "linux",
        "identity": ROOT.pub,
        "devices": [{"identity": ROOT.pub, "device": DEVICE.pub}],
        "identities": [{"key": OTHER.pub, "state": "waiting"}],
        "follows": followed,
        "limits": [{"key": followed[1], "bytes": 50_000_000}],
        "groups": [{
            "id": gid, "name": "テストバンド", "founder": ROOT.pub, "identity": ROOT.pub, "state": "joined",
            "joined": T0, "folder": band,
            "invites": [{"invite": invite, "created": T0 + 60_000, "name": "Alice"}],
        }],
        "folders": [{"path": "/home/user/Music", "shared": True, "groups": []},
                    {"path": band, "shared": False, "groups": [gid]}],
        "settings": {"bootstrap": [], "upload_slots": 4, "wifi_only": False},
        "prefs": {"android": {"filters": ["flac"], "theme": "dark"}},
        "entries": [[bytes.fromhex(device["entry_bytes"]), bytes.fromhex(device["sig"])],
                    [bytes.fromhex(charter["entry_bytes"]), bytes.fromhex(charter["sig"])]],
        "blobs": [blob_bytes],
    }
    payload, sealed = seal_backup(value, DEVICE)
    eph_secret = b3(b"backup vector ephemeral key")
    file_key = b3(b"backup vector file key")[:16]
    nonce = b3(b"backup vector payload nonce")[:16]
    head = b"sazanami backup v1\n" + bech32m.encode("szn", ROOT.pub).encode() + b"\n"
    file = head + age_encrypt(sealed, recipient, eph_secret, file_key, nonce)

    unknown = dict(value)
    unknown["later"] = {"x": 1}
    unknown["groups"] = [dict(value["groups"][0], colour="red")]
    _, sealed_unknown = seal_backup(unknown, DEVICE)
    newer = dict(value, v=2)
    _, sealed_newer = seal_backup(newer, DEVICE)
    return {
        "description": "A backup file (SPEC §10, Backups) of RFC 8032 test key 1's identity, made by its device "
                       "test key 2 (`device` entry as in entries.json); the other identity is test key 3, the group "
                       "and invite those of groups.json. `age`: the X25519 secret derived from the root key's seed "
                       "(the first half of SHA-512 of it), the recipient (the identity key in Montgomery form) and "
                       "its age1 text, and the age random values fixed here (ephemeral secret, file key, payload "
                       "nonce). `map`: the backup map's deterministic CBOR; `payload` its zstd frame (level 9, as "
                       "made here: another zstd may compress it to other bytes); `sealed` the signed age plaintext; "
                       "`file` the whole file. `unknown_fields`: a sealed plaintext whose map has fields a reader "
                       "ignores (it reads as `map`); `newer`: one with `v` 2, refused as from a newer version.",
        "spec": "§10",
        "generator": GENERATOR,
        "keys": {"root": ROOT.pub.hex(), "device": DEVICE.pub.hex(), "other": OTHER.pub.hex()},
        "age": {
            "secret": secret.hex(), "recipient": recipient.hex(),
            "recipient_text": bech32m.encode("age", recipient, bech32m.BECH32_CONST),
            "ephemeral_secret": eph_secret.hex(), "file_key": file_key.hex(), "nonce": nonce.hex(),
        },
        "diag": cbor.diag(value),
        "map": cbor.encode(value).hex(),
        "payload": payload.hex(),
        "sealed": sealed.hex(),
        "file": file.hex(),
        "unknown_fields": sealed_unknown.hex(),
        "newer": sealed_newer.hex(),
    }


# ------------------------------------------------------------------------------------------------------ cbor_reject.json

def kv(k, raw_value):
    return cbor.encode(k) + raw_value


def cmap(pairs):
    return head(5, len(pairs)) + b"".join(pairs)


def gen_cbor_reject():
    ts = T0 + 100
    body_ok = {"key": OTHER.pub, "note": "x"}
    base = entry_value("trust", body_ok, ts, DEVICE)
    E = cbor.encode
    canon = E(base)

    def top(v=None, ts_raw=None, body_raw=None, type_raw=None, author_raw=None, extra=None):
        pairs = [kv("v", v or E(1)), kv("ts", ts_raw or E(ts))]
        if extra:
            pairs.append(extra)
        pairs += [kv("body", body_raw or E(body_ok)), kv("type", type_raw or E("trust")),
                  kv("author", author_raw or E(ROOT.pub)), kv("signer", E(DEVICE.pub))]
        return cmap(pairs)

    assert top() == canon

    def body(note_raw=None, extra_first=None):
        pairs = ([extra_first] if extra_first else []) + [kv("key", E(OTHER.pub)), kv("note", note_raw or E("x"))]
        return cmap(pairs)

    def nested(depth):
        return b"\x81" * (depth - 1) + b"\x80"

    unsorted = cbor.encode({"author": ROOT.pub, "signer": DEVICE.pub, "ts": ts, "type": "trust", "v": 1,
                            "body": body_ok}, sort=False)
    dup_type = head(5, 7) + kv("v", E(1)) + kv("ts", E(ts)) + kv("body", E(body_ok)) + kv("type", E("trust")) + \
        kv("type", E("trust")) + kv("author", E(ROOT.pub)) + kv("signer", E(DEVICE.pub))
    rejects = [
        ("unsorted keys", unsorted),
        ("unsorted keys in a nested map", top(body_raw=cmap([kv("note", E("x")), kv("key", E(OTHER.pub))]))),
        ("duplicate key", dup_type),
        ("indefinite-length map", top(body_raw=b"\xbf" + kv("key", E(OTHER.pub)) + kv("note", E("x")) + b"\xff")),
        ("indefinite-length array", top(extra=kv("zz", b"\x9f\x01\x02\xff"))),
        ("indefinite-length text", top(type_raw=b"\x7f\x63tru\x62st\xff")),
        ("indefinite-length bytes", top(author_raw=b"\x5f" + E(ROOT.pub[:16]) + E(ROOT.pub[16:]) + b"\xff")),
        ("non-shortest integer", top(v=b"\x18\x01")),
        ("non-shortest length", top(body_raw=body(note_raw=b"\x78\x01x"))),
        ("tag", top(ts_raw=b"\xc1" + E(ts))),
        ("float (half precision)", top(v=b"\xf9\x3c\x00")),
        ("float (double precision)", top(v=b"\xfb\x3f\xf0\x00\x00\x00\x00\x00\x00")),
        ("null", top(body_raw=body(note_raw=b"\xf6"))),
        ("undefined", top(body_raw=body(note_raw=b"\xf7"))),
        ("simple value", top(body_raw=body(note_raw=b"\xf0"))),
        ("integer map key", top(body_raw=cmap([b"\x01\x00", kv("key", E(OTHER.pub)), kv("note", E("x"))]))),
        ("byte string map key", top(body_raw=cmap([b"\x42kk\x00", kv("key", E(OTHER.pub)), kv("note", E("x"))]))),
        ("invalid UTF-8 text", top(body_raw=body(note_raw=b"\x62\xff\xfe"))),
        ("trailing bytes", canon + b"\x00"),
        ("truncated", canon[:-1]),
        ("nesting depth 17", top(extra=kv("zz", nested(16)))),
    ]
    out = []
    for name, eb in rejects:
        assert eb != canon
        sig = sign_entry(eb, DEVICE)
        out.append({"name": name, "entry_bytes": eb.hex(), "sig": sig.hex(), "wire": wire(eb, sig).hex()})
    accepts = []
    for name, eb in [("canonical base entry", canon),
                     ("unknown key (kept and ignored)", top(extra=kv("zz", E(1)))),
                     ("nesting depth 16", top(extra=kv("zz", nested(15))))]:
        sig = sign_entry(eb, DEVICE)
        accepts.append({"name": name, "entry_bytes": eb.hex(), "entry_id": b3(eb).hex(), "sig": sig.hex(),
                        "wire": wire(eb, sig).hex()})
    return {
        "description": "Encodings a receiver must reject (SPEC §5), each a `trust` entry by the device of "
                       "entries.json with one defect, and a valid signature over its bytes: the encoding check, "
                       "not the signature, must reject them. Depth counts containers: the entry map is depth 1. "
                       "`accept` holds entries the encoding check must pass.",
        "spec": "§5",
        "generator": GENERATOR,
        "reject": out,
        "accept": accepts,
    }


# --------------------------------------------------------------------------------------------------------- outboard.json

BLOCK = 16384


def bao_outboard(data):
    """bao-tree post-order outboard with 16 KiB blocks, from SPEC §4: for every node above block level, in
    post-order, the pair (left child hash, right child hash)."""
    if len(data) <= BLOCK:
        return b"", blake3_ref.blake3(data)
    pairs = []

    def rec(d, first_chunk, root):
        if len(d) <= BLOCK:
            return blake3_ref.subtree_cv(d, first_chunk, False)
        ll = blake3_ref.left_len(len(d))
        left = rec(d[:ll], first_chunk, False)
        right = rec(d[ll:], first_chunk + ll // blake3_ref.CHUNK_LEN, False)
        pairs.append(left + right)
        return blake3_ref.parent_cv(left, right, root)

    root = rec(data, 0, True)
    return b"".join(pairs), root


def pattern(n):
    return bytes(i % 251 for i in range(n))


def gen_outboard():
    cases = []
    for size in [0, 1, BLOCK, BLOCK + 1, 3 * BLOCK, 5 * BLOCK + 100, (1 << 20) + 16]:
        data = pattern(size)
        ob, root = bao_outboard(data)
        assert root == b3(data)
        blocks = max(1, -(-size // BLOCK))
        assert len(ob) == 64 * (blocks - 1)
        cases.append({"size": size, "blocks": blocks, "root": root.hex(), "outboard_len": len(ob),
                      "outboard": ob.hex(), "outboard_blake3": b3(ob).hex()})
    return {
        "description": "Post-order outboards (SPEC §4) with 16 KiB blocks of the input bytes i mod 251, i = 0.. "
                       "size - 1. The root equals BLAKE3 of the input.",
        "spec": "§4",
        "generator": GENERATOR,
        "cases": cases,
    }


# ----------------------------------------------------------------------------------------------------------- pieces.json

def gen_pieces():
    tracks = []
    for name, bits, ch, frames in [("16-bit stereo, 4 pieces", 16, 2, 1000000),
                                   ("24-bit stereo, 3 pieces", 24, 2, 500000),
                                   ("16-bit stereo, size exactly 2 MiB", 16, 2, 524284),
                                   ("24-bit stereo, one piece", 24, 2, 1000)]:
        fs = ch * bits // 8
        size = 16 + frames * fs
        n = audio.piece_count(size)
        pieces = []
        for k in range(n):
            b0, b1, f0, f1 = audio.piece_bounds(k, frames, fs)
            pieces.append({"k": k, "b0": b0, "b1": b1, "f0": f0, "f1": f1})
        tracks.append({"name": name, "bits": bits, "channels": ch, "frame_size": fs, "frames": frames, "size": size,
                       "pieces": pieces})
    blob_size = 5 * (1 << 19) + 7
    blobs = [{"size": blob_size, "pieces": [{"k": k, "b0": k << 20, "b1": min(blob_size, (k + 1) << 20)}
                                            for k in range(audio.piece_count(blob_size))]}]
    return {
        "description": "Piece bounds (SPEC §4): bytes [b0, b1) of S and the frames [f0, f1) that cover them, for "
                       "every piece; and the 1 MiB grid over a blob.",
        "spec": "§4",
        "generator": GENERATOR,
        "tracks": tracks,
        "blobs": blobs,
    }


# ------------------------------------------------------------------------------------------------------------ paths.json

def gen_paths():
    names = [
        "AC/DC", "Title: Subtitle?", 'a\\b*c"d<e>f|g', "tab\there\u0001", "name...", "name . . ", "CON", "con.txt",
        "Aux", "com1.flac", "LPT9.log", "CON.", "été", "あ" * 100, "a" * 254 + " b", "COM10.flac",
        "ok name.flac", "con." + "x" * 251, "con." + "x" * 249 + " y",
        "...", "\u0001\u0002", " . ", "", "COM\u00b9.txt", "lpt\u00b3", "Com\u00b2", "COM\u2074.txt",
        "e\u0001\u0301", "<\u0338", "a\u0000/b",
    ]
    mapped = []
    for n in names:
        m = text.map_name(n)
        assert text.path_error(m) is None, (n, m)
        mapped.append({"name": n, "mapped": m})
    valid = ["01. タイトル.flac", "Scans/Back.jpg", "COM10.flac", "CONSOLE.txt", "con_.txt", ".hidden",
             " leading space.flac", "a" * 255, "/".join(["d" * 255] * 3 + ["d" * 254, "e"]), "é.flac",
             "file.with.dots.flac", "LPT0.txt", "Ａ：Ｂ.flac", "COM\u2074.txt", "COM\u00b9x.txt", "_"]
    for p in valid:
        assert text.path_error(p) is None, p
    assert len(valid[8].encode()) == 1024
    invalid = ["", "/abs.flac", "a//b.flac", "a/", "./a.flac", "a/./b.flac", "a/../b.flac", "..", "a\\b.flac",
               "a:b.flac", "a*b.flac", "a?b.flac", 'a"b.flac', "a<b.flac", "a>b.flac", "a|b.flac", "a\u0000b",
               "a\u001fb", "a\u007fb", "tab\there", "CON", "con.txt", "Nul.tar.gz", "Scans/PRN.jpg", "com1",
               "lpt9.log", "aux", "name.", "name ", "Scans./a.jpg", "dir /a.jpg", "é.flac", "a" * 256,
               "/".join(["d" * 255] * 3 + ["d" * 254, "ef"]), "COM\u00b9", "lpt\u00b3.log", "Scans/Com\u00b2.jpg"]
    inv = []
    for p in invalid:
        e = text.path_error(p)
        assert e is not None, p
        inv.append({"path": p, "reason": e})
    sets = [["Cover.jpg", "cover.JPG"], ["Scans/Back.jpg", "scans/back.jpg"], ["Straße.flac", "STRASSE.flac"],
            ["a", "a/b"], ["Scans", "SCANS/Back.jpg"], ["x/y/z.jpg", "X/Y"]]
    colliding = []
    for s in sets:
        assert all(text.path_error(p) is None for p in s)
        colliding.append({"paths": s, "reason": text.collision_error(s)})
        assert colliding[-1]["reason"] is not None
    ok_sets = [["Ａ.flac", "A.flac"], ["Scans/a.jpg", "SCANS/b.jpg"], ["a b", "a/b"], ["Scans.jpg", "Scans/Back.jpg"],
               ["ab/c", "a"]]
    for s in ok_sets:
        assert text.collision_error(s) is None
    records = []
    for name, discs, files in [
        ("track path equal to a file path", [("tracks", ["01.flac", "02.flac"])], ["01.flac", "a.log"]),
        ("track path equal to a file path after case folding", [("tracks", ["01.FLAC"])], ["01.flac"]),
        ("two tracks with one path", [("tracks", ["01.flac", "01.flac"])], []),
        ("tracks of two discs with one path", [("tracks", ["01.flac"]), ("tracks", ["01.flac"])], []),
        ("a file inside a track's path", [("tracks", ["a"])], ["a/b.jpg"]),
        ("a file inside another file's path", [("tracks", ["01.flac"])], ["Scans", "Scans/Back.jpg"]),
        ("tracks of an image disc share the image path", [("image", ["CD.flac"] * 3)], ["CD.cue", "CD.log"]),
        ("two image discs with one image path", [("image", ["CD.flac"] * 2), ("image", ["CD.flac"] * 2)], []),
        ("image path equal to a file path", [("image", ["CD.flac"] * 2)], ["cd.flac"]),
        ("image disc tracks whose paths differ in case", [("image", ["CD.flac", "cd.flac"])], []),
        ("disc folders", [("tracks", ["Disc 1/01.flac", "Disc 1/02.flac"]), ("tracks", ["Disc 2/01.flac"])],
         ["Disc 1/disc1.log", "Disc 2/disc2.log", "Scans/Back.jpg"]),
        ("image discs with their own image", [("image", ["CD1.flac"] * 2), ("image", ["CD2.flac"] * 2)],
         ["CD1.cue", "CD2.cue"]),
    ]:
        assert all(text.path_error(p) is None for _, t in discs for p in t + files)
        records.append({"name": name, "discs": [{"layout": layout, "tracks": t} for layout, t in discs],
                        "files": files, "reason": text.record_paths_error(discs, files)})
    return {
        "description": "Path rules and name mapping (SPEC §10). `map`: names and their mapped forms. `valid` and "
                       "`invalid`: single paths. `colliding`: sets of paths that make a record invalid together "
                       "(two equal after NFC and full Unicode case folding, or one a folder of another), with the "
                       "reason; `not_colliding`: sets that do not. `records`: the release rule of SPEC §5 over a "
                       "record's track paths (per disc, with its layout) and file paths; `reason` is null when the "
                       "record's paths are valid together (the tracks of one image disc share their image's path).",
        "spec": "§10",
        "generator": GENERATOR,
        "map": mapped,
        "valid": valid,
        "invalid": inv,
        "colliding": colliding,
        "not_colliding": ok_sets,
        "records": records,
    }


# -------------------------------------------------------------------------------------------------------- normalise.json

def gen_normalise():
    inputs = [
        "あいうえお", "ｱｲｳｴｵ", "ｶﾞｷﾞｸﾞ", "ﾎﾟｯﾌﾟ", "１２３ＡＢＣ", "Ｔｏｕｈｏｕ　Ｐｒｏｊｅｃｔ",
        "東方〜幻想郷", "東方～幻想郷", "a⁓b", "a~b", "ゲーム", "ｹﾞｰﾑ", "ゲ―ム", "ゲ‐ム",
        "  Hello   World  ", "a\tb\nc", "Straße", "ΣΊΣΥΦΟΣ", "ゔゕゖ", "Ⅷ", "㈱テスト", "Ǆ", "",
        "東方Project ～ 幻想郷", "ＴＥＳＴ－０００１", "ゲ\u2014ム", "TEST\u22120001", "a-b",
    ]
    return {
        "description": "Search normalisation (SPEC §11): input and output. Whitespace is Unicode White_Space.",
        "spec": "§11",
        "generator": GENERATOR,
        "cases": [{"input": s, "output": text.normalise(s)} for s in inputs],
    }


# ------------------------------------------------------------------------------------------------------------------ main

def dump(obj):
    return json.dumps(obj, ensure_ascii=False, indent=1) + "\n"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default=os.path.join(ROOT_DIR, "tests", "vectors"))
    ap.add_argument("--check", action="store_true")
    args = ap.parse_args()
    cd_vec = gen_cd()
    toc_vec = gen_toc()
    version_vec = gen_version()
    files = {
        "pcm.json": gen_pcm(),
        "cd.json": cd_vec,
        "toc.json": toc_vec,
        "version.json": version_vec,
        "entries.json": gen_entries(cd_vec, toc_vec),
        "groups.json": gen_groups(),
        "backup.json": gen_backup(),
        "cbor_reject.json": gen_cbor_reject(),
        "keys.json": gen_keys(),
        "phrase.json": gen_phrase(),
        "dht.json": gen_dht(version_vec, toc_vec),
        "outboard.json": gen_outboard(),
        "pieces.json": gen_pieces(),
        "paths.json": gen_paths(),
        "normalise.json": gen_normalise(),
    }
    bad = 0
    for name, obj in files.items():
        path = os.path.join(args.out, name)
        data = dump(obj)
        if args.check:
            with open(path, encoding="utf-8") as f:
                if f.read() != data:
                    print("differs:", name)
                    bad += 1
        else:
            os.makedirs(args.out, exist_ok=True)
            with open(path, "w", encoding="utf-8") as f:
                f.write(data)
    print(("checked " if args.check else "wrote ") + str(len(files)) + " files" + (f", {bad} differ" if bad else ""))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
