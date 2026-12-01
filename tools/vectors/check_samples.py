"""Sanity-checks the Python reference (sznref) against real rips, read in place.

    python tools/vectors/check_samples.py <dir with CD rip ZIPs> [<dir with digital ZIPs>]

For every ZIP of the first folder: the EAC log's "Copy CRC" against crc32 (or crc32_skip_zero when the log says null
samples are not used), and its AccurateRip values against ar1/ar2 (SPEC §3), with the first and last track of the
log's TOC. For every FLAC in both folders: the STREAMINFO MD5 against MD5 of S without its header (SPEC §2). FLACs
are decoded with the `flac` command line tool. Prints counts only; nothing is written.
"""

import hashlib
import os
import re
import subprocess
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from sznref import audio  # noqa: E402


def decode(flac_bytes):
    """(raw little-endian signed body, bits, rate, channels, STREAMINFO md5) of a FLAC file."""
    si = flac_bytes.find(b"fLaC") + 4 + 4  # STREAMINFO body after the 4-byte block header
    b = flac_bytes[si:si + 34]
    rate = (b[10] << 12) | (b[11] << 4) | (b[12] >> 4)
    channels = ((b[12] >> 1) & 7) + 1
    bits = (((b[12] & 1) << 4) | (b[13] >> 4)) + 1
    md5 = b[18:34]
    raw = subprocess.run(["flac", "-d", "-c", "-s", "--force-raw-format", "--endian=little", "--sign=signed", "-"],
                         input=flac_bytes, capture_output=True, check=True).stdout
    return raw, bits, rate, channels, md5


def read_log(data):
    if data.startswith(b"\xff\xfe"):
        return data[2:].decode("utf-16-le", errors="replace")
    for enc in ("utf-8", "cp932", "latin-1"):
        try:
            return data.decode(enc)
        except UnicodeDecodeError:
            pass
    return data.decode("latin-1")


def parse_eac(text):
    """{track n: {copy_crc, ar: (version, crc)}}, toc track numbers (audio), null-samples-used flag."""
    nulls = re.search(r"Null samples used in CRC calculations\s*:\s*(\w+)", text)
    toc = [int(m.group(1)) for m in re.finditer(r"^\s+(\d+)\s+\|\s+\d+:\d+\.\d+\s+\|", text, re.M)]
    tracks = {}
    for block in re.split(r"\n(?=Track\s+\d+\s*\n)", text):
        m = re.match(r"Track\s+(\d+)\s*\n", block)
        if not m:
            continue
        t = {}
        c = re.search(r"Copy CRC ([0-9A-F]{8})", block)
        if c:
            t["copy_crc"] = int(c.group(1), 16)
        a = re.search(r"Accurately ripped \(confidence \d+\)\s+\[([0-9A-Fa-f]{8})\]\s+\(AR v(\d)\)", block)
        if a:
            t["ar"] = (int(a.group(2)), int(a.group(1), 16))
        tracks[int(m.group(1))] = t
    return tracks, toc, (nulls.group(1).lower() == "yes") if nulls else None


def check_cd(path, totals):
    z = zipfile.ZipFile(path)
    names = z.namelist()
    logs = [n for n in names if n.lower().endswith(".log")]
    flacs = sorted(n for n in names if n.lower().endswith(".flac"))
    tracks, toc, nulls_used = parse_eac(read_log(z.read(logs[0])))
    first, last = min(toc or tracks), max(toc or tracks)
    for i, name in enumerate(flacs):
        n = i + 1
        raw, bits, rate, ch, md5 = decode(z.read(name))
        totals["flac"] += 1
        totals["md5_ok"] += hashlib.md5(raw).digest() == md5
        t = tracks.get(n, {})
        if "copy_crc" in t:
            crc = audio.crc32(raw) if nulls_used is not False else audio.crc32_skip_zero_np(raw)
            totals["crc"] += 1
            totals["crc_ok"] += crc == t["copy_crc"]
        if "ar" in t:
            ver, want = t["ar"]
            ar1, ar2 = audio.accuraterip_np(raw, n == first, n == last)
            totals[f"ar{ver}"] += 1
            totals[f"ar{ver}_ok"] += (ar1 if ver == 1 else ar2) == want


def check_digital(path, totals):
    z = zipfile.ZipFile(path)
    for name in sorted(n for n in z.namelist() if n.lower().endswith(".flac")):
        raw, bits, rate, ch, md5 = decode(z.read(name))
        totals[f"digital_{bits}bit"] += 1
        totals[f"digital_{bits}bit_md5_ok"] += hashlib.md5(raw).digest() == md5


def main():
    totals = {k: 0 for k in ("flac", "md5_ok", "crc", "crc_ok", "ar1", "ar1_ok", "ar2", "ar2_ok")}
    for z in sorted(os.listdir(sys.argv[1])):
        if z.endswith(".zip"):
            check_cd(os.path.join(sys.argv[1], z), totals)
    if len(sys.argv) > 2:
        for z in sorted(os.listdir(sys.argv[2])):
            if z.endswith(".zip"):
                for k in ("digital_16bit", "digital_16bit_md5_ok", "digital_24bit", "digital_24bit_md5_ok"):
                    totals.setdefault(k, 0)
                check_digital(os.path.join(sys.argv[2], z), totals)
    for k, v in totals.items():
        print(f"{k}: {v}")


if __name__ == "__main__":
    main()
