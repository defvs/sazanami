#!/usr/bin/env python3
"""End-to-end checks of Sazanami (docs/PLAN.md, "Acceptance checks"): several local nodes on 127.0.0.1, each with its
own data folder, driven only through the `szn` command, on the owner's samples (read in place, never changed) and on
the synthetic rips of `szn-fixtures`.

Build first (release), then run under a memory cap from the repository root:

    cargo build --release -p szn-cli -p szn-fixtures
    heavy run --mem 24G --label sazanami:e2e -- python3 -I tools/e2e/e2e.py \\
        --bin "$CARGO_TARGET_DIR/release" --data ~/.cache/sazanami/e2e --scratch /workspace/sazanami/scratch/e2e

`--data` holds the nodes' data folders (SQLite: a local disk, never NFS); `--scratch` holds the prepared inputs
(converted and changed copies of samples, synthetic releases, fixtures) and every download (about 7 GB). Prepared
inputs are kept between runs; `--fresh` makes them again. Node data and downloads are deleted at the end of a run
that passed (`--keep` keeps them). `--checks 1,3` runs only some checks (and what they need); checks 13 to 17, 29
and 30 need no samples.

Samples are picked by their properties (CD or digital, size, bit depth), never by name. Releases made up for the
checks have made-up names.

Nodes: `boot` (the bootstrap peer); `n1` (holds and imports every sample); `n1b` (a second device of n1's identity);
`m` (a mirror that trusts n1); `n2` (a WavPack copy of a sample in its library, and a renamed, retagged copy outside
it); `c1` and `c2` (curators: both trust n1, c2 also n5); `n3` (follows c1, then c2); `n4`; `n5` (publishes a release c1 blocks, and downloads
for check 10); `w1` to `w4` (check 13: recovery words); `fd` (a founder: their identity and a group), `ad` (the
group's admin, joining without its root key) and `fl` (follows both) for checks 14 to 16, with `idboot` as their
bootstrap peer when the samples are not run; `imp` (check 17: imports from folders that are not shared); `qa` (an
author), `qs` (a second device of qa's identity, then stolen) and `qf` (follows qa with a small limit) for check 29,
with `qboot` as their bootstrap peer when no other check made one; `ba` (check 30: a user restored from a backup),
`bg` (founds a group ba joins), `bk0` to `bk2` (keys ba follows, never started) and `bn` (another node of ba's
identity), with `bboot` as their bootstrap peer when no other check made one.
"""

import argparse
import concurrent.futures
import json
import os
import random
import re
import select
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import traceback
import unicodedata
import zipfile
import zlib
from pathlib import Path

ARGS = None
RESULTS = []  # (check, ok, text)
NODES = {}
T0 = time.time()

# Checks with their own node and inputs: `--checks` naming only these skips the samples and the other nodes.
ALONE = {13, 14, 15, 16, 17, 29, 30}

# Upload rate of n1 and n2, bytes per second: slow enough that a download of the smallest CD sample lasts long
# enough for a second node to join it (check 4) and to kill a node in the middle (check 10).
SLOW_UPLOAD = 2_000_000


def log(msg):
    print(f"[{time.time() - T0:7.1f}s] {msg}", flush=True)


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


def result(check, ok, text):
    RESULTS.append((check, ok, text))
    log(f"check {check}: {'PASS' if ok else 'FAIL'}: {text}")


def wanted(check):
    return ARGS.checks is None or check in ARGS.checks


def run(cmd, timeout=600, check=True, **kw):
    p = subprocess.run([str(c) for c in cmd], capture_output=True, timeout=timeout, **kw)
    if check and p.returncode != 0:
        raise Fail(f"{' '.join(map(str, cmd))[:300]}: exit {p.returncode}: {p.stderr.decode(errors='replace')[-800:]}")
    return p


def wait_for(what, cond, timeout, every=2.0, on_retry=None):
    """Calls cond() until it returns something true; on_retry() runs between tries (a sync, say)."""
    end = time.time() + timeout
    last = None
    while True:
        try:
            v = cond()
            if v:
                return v
        except Fail as e:
            last = e
        if time.time() > end:
            raise Fail(f"timed out after {timeout} s waiting for {what}" + (f" (last error: {last})" if last else ""))
        if on_retry:
            try:
                on_retry()
            except Fail as e:
                last = e
        time.sleep(every)


# ---------------------------------------------------------------------------------------------------------------
# Nodes


class Node:
    def __init__(self, name):
        self.name = name
        self.dir = ARGS.data / name
        self.dl = ARGS.scratch / "run" / "dl" / name
        self.proc = None
        self.peer_id = None
        self.key = None
        self.device = None
        self.extra = {}
        NODES[name] = self

    def config(self, **extra):
        self.extra.update(extra)
        c = {
            "api_listen": "127.0.0.1:0",
            "p2p_listen": ["/ip4/127.0.0.1/tcp/0"],
            "bootstrap": [ARGS.boot_addr] if getattr(ARGS, "boot_addr", None) else [],
            "mdns": False,
            "upnp": False,
            "relay_server": False,
            "assume_reachable": True,
            "accuraterip": False,
            "download_dir": str(self.dl),
            "sync_interval_secs": 15,
            "announce_tick_secs": 2,
            "rescan_minutes": 0,
            "watch": False,
            "track_cache_bytes": 1 << 30,
            "outboard_cache_bytes": 256 << 20,
        }
        c.update(self.extra)
        lines = []
        for k, v in c.items():
            lines.append(f"{k} = {json.dumps(v)}")
        (self.dir / "config.toml").write_text("\n".join(lines) + "\n")

    def init(self, root_key=None, label=None):
        self.dir.mkdir(parents=True, exist_ok=True)
        self.dl.mkdir(parents=True, exist_ok=True)
        args = ["init"]
        if root_key:
            args += ["--root-key", root_key]
        else:
            args += ["--root-key-out", self.dir / "root.key"]
        if label:
            args += ["--label", label]
        v = self.szn(*args)
        self.key = v["identity"]
        self.device = v["device"]
        return v

    @property
    def root_key(self):
        return self.dir / "root.key"

    def launch(self):
        api = self.dir / "api.json"
        if api.exists():
            api.unlink()
        logf = open(self.dir / "daemon.log", "ab")
        env = dict(os.environ, SZN_LOG=os.environ.get("SZN_LOG", "info"))
        self.proc = subprocess.Popen(
            [ARGS.szn, "--data-dir", self.dir, "daemon"], stdout=logf, stderr=subprocess.STDOUT, env=env
        )
        logf.close()

    def wait_ready(self, timeout=300):
        api = self.dir / "api.json"

        def ready():
            if self.proc.poll() is not None:
                raise Fail(f"{self.name}: the daemon exited with {self.proc.returncode} (see {self.dir}/daemon.log)")
            if not api.exists():
                return False
            st = self.szn("status", timeout=60)
            net = st.get("net") or {}
            if not net.get("running") or not net.get("listen"):
                return False
            return st

        st = wait_for(f"{self.name} to start", ready, timeout, every=1.0)
        self.peer_id = st["net"]["peer_id"]
        self.key = st["identity"]
        return st

    def start(self):
        self.launch()
        return self.wait_ready()

    def stop(self, timeout=120):
        if not self.proc or self.proc.poll() is not None:
            return
        try:
            self.szn("stop", json_out=False, timeout=30)
        except Exception:
            pass
        try:
            self.proc.wait(timeout)
        except subprocess.TimeoutExpired:
            log(f"{self.name} did not stop in {timeout} s; killing PID {self.proc.pid}")
            self.proc.kill()
            self.proc.wait(30)

    def kill9(self):
        os.kill(self.proc.pid, signal.SIGKILL)
        self.proc.wait(30)

    def p2p_addr(self):
        st = self.szn("status")
        return st["net"]["listen"][0]

    def szn_raw(self, *args, json_out=True, timeout=1800, stdin=None, env=None):
        cmd = [ARGS.szn, "--data-dir", self.dir] + (["--json"] if json_out else []) + list(args)
        kw = {}
        if stdin is not None:
            kw["input"] = stdin.encode()
        if env:
            kw["env"] = dict(os.environ, **env)
        return run(cmd, timeout=timeout, check=False, **kw)

    def szn(self, *args, json_out=True, timeout=1800, ok_codes=(0,), stdin=None, env=None):
        p = self.szn_raw(*args, json_out=json_out, timeout=timeout, stdin=stdin, env=env)
        if p.returncode not in ok_codes:
            raise Fail(
                f"{self.name}: szn {' '.join(map(str, args))[:200]}: exit {p.returncode}: "
                f"{p.stderr.decode(errors='replace').strip()[-600:]}"
            )
        if not json_out:
            return p.stdout.decode(errors="replace")
        out = p.stdout.decode()
        return json.loads(out) if out.strip() else None

    def sync(self):
        return self.szn("sync", timeout=300)


def start_all(nodes):
    for n in nodes:
        n.launch()
    for n in nodes:
        n.wait_ready()
        log(f"{n.name} up: peer {n.peer_id[-8:]}, key {n.key[:16]}…")


def stop_all():
    for n in NODES.values():
        try:
            n.stop(timeout=60)
        except Exception as e:
            log(f"stopping {n.name}: {e}")


# ---------------------------------------------------------------------------------------------------------------
# Files


def flac_blocks(path_or_bytes):
    """The metadata blocks of a FLAC file: [(type, bytes)]."""
    if isinstance(path_or_bytes, (bytes, bytearray)):
        import io

        f = io.BytesIO(path_or_bytes)
    else:
        f = open(path_or_bytes, "rb")
    with f:
        head = f.read(10)
        if head[:3] == b"ID3":
            size = (head[6] << 21) | (head[7] << 14) | (head[8] << 7) | head[9]
            f.seek(10 + size)
        else:
            f.seek(0)
        need(f.read(4) == b"fLaC", f"{path_or_bytes if not isinstance(path_or_bytes, bytes) else 'data'}: not FLAC")
        blocks = []
        while True:
            h = f.read(4)
            t, ln = h[0] & 0x7F, int.from_bytes(h[1:4], "big")
            blocks.append((t, f.read(ln)))
            if h[0] & 0x80:
                return blocks


def streaminfo(blocks):
    si = blocks[0][1]
    bits = (((si[12] & 1) << 4) | (si[13] >> 4)) + 1
    return {"bits": bits, "md5": si[18:34].hex()}


def tags_of(blocks):
    """VORBIS_COMMENT and PICTURE blocks as they are."""
    return [b for t, b in blocks if t == 4], [b for t, b in blocks if t == 6]


def vendor_of(blocks):
    vc = [b for t, b in blocks if t == 4]
    if not vc:
        return None
    n = int.from_bytes(vc[0][:4], "little")
    return vc[0][4 : 4 + n].decode(errors="replace")


def vorbis(blocks):
    """The comments of the first VORBIS_COMMENT block: [(KEY, value)]."""
    vc = [b for t, b in blocks if t == 4]
    if not vc:
        return []
    b = vc[0]
    n = int.from_bytes(b[:4], "little")
    pos, out = 8 + n, []
    for _ in range(int.from_bytes(b[4 + n : 8 + n], "little")):
        ln = int.from_bytes(b[pos : pos + 4], "little")
        k, _, v = b[pos + 4 : pos + 4 + ln].decode(errors="replace").partition("=")
        out.append((k.upper(), v))
        pos += 4 + ln
    return out


def pictures(blocks):
    """The PICTURE blocks: [(type, mime, data)]."""
    out = []
    for t, d in blocks:
        if t != 6:
            continue
        ml = int.from_bytes(d[4:8], "big")
        dl = int.from_bytes(d[8 + ml : 12 + ml], "big")
        off = 12 + ml + dl + 16
        pl = int.from_bytes(d[off : off + 4], "big")
        out.append((int.from_bytes(d[:4], "big"), d[8 : 8 + ml].decode(), d[off + 4 : off + 4 + pl]))
    return out


def png_bytes(w, h, seed):
    """A small RGB PNG of noise."""
    rng = random.Random(seed)
    raw = b"".join(b"\x00" + rng.randbytes(w * 3) for _ in range(h))

    def chunk(kind, data):
        return len(data).to_bytes(4, "big") + kind + data + zlib.crc32(kind + data).to_bytes(4, "big")

    ihdr = w.to_bytes(4, "big") + h.to_bytes(4, "big") + bytes([8, 2, 0, 0, 0])
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def pcm_crc(path):
    """CRC32 of the decoded PCM (little-endian, signed), as EAC computes it with null samples."""
    p = subprocess.Popen(
        ["flac", "-d", "-c", "-s", "--force-raw-format", "--endian=little", "--sign=signed", str(path)],
        stdout=subprocess.PIPE,
    )
    crc = 0
    while True:
        b = p.stdout.read(1 << 20)
        if not b:
            break
        crc = zlib.crc32(b, crc)
    need(p.wait() == 0, f"flac could not decode {path}")
    return crc


def zip_files(path):
    """Non-folder member names of a ZIP, decoded as zipfile does."""
    with zipfile.ZipFile(path) as z:
        return [i.filename for i in z.infolist() if not i.is_dir()]


def zip_top(names):
    tops = {n.split("/")[0] for n in names}
    return tops.pop() if len(tops) == 1 and all("/" in n for n in names) else None


def is_audio(name):
    return name.lower().endswith((".flac", ".wav", ".wv"))


def free_bytes(path):
    s = os.statvfs(path)
    return s.f_bavail * s.f_frsize


def tree(path):
    """Every file and folder under path, relative."""
    out = set()
    for root, dirs, files in os.walk(path):
        for n in dirs + files:
            out.add(os.path.relpath(os.path.join(root, n), path))
    return out


def files_under(path):
    """Every file under path, relative, with `/`."""
    return {p.relative_to(path).as_posix() for p in Path(path).rglob("*") if p.is_file()}


def empty_dirs(path):
    return [r for r, d, f in os.walk(path) if not d and not f]


def compare_zip(orig_path, new_path):
    """A rebuilt ZIP against the original: (problems, other files byte-identical, audio files with the original's
    tags, pictures and MD5, same vendor string, pictures)."""
    orig, new = zip_files(orig_path), zip_files(new_path)
    problems = []
    if Path(new_path).name != Path(orig_path).name:
        problems.append("ZIP name differs")
    if zip_top(orig) != zip_top(new):
        problems.append("top folder differs")
    if set(orig) != set(new):
        problems.append(f"members differ: {len(set(orig) - set(new))} missing, {len(set(new) - set(orig))} extra")
    same, audio, vendor, pics = 0, 0, 0, 0
    with zipfile.ZipFile(orig_path) as zo, zipfile.ZipFile(new_path) as zn:
        for name in set(orig) & set(new):
            a, b = zo.getinfo(name), zn.getinfo(name)
            if not is_audio(name):
                if (a.CRC, a.file_size) == (b.CRC, b.file_size):
                    same += 1
                else:
                    problems.append(f"a {Path(name).suffix} file differs")
                continue
            ba, bb = flac_blocks(zo.read(name)), flac_blocks(zn.read(name))
            if tags_of(ba) == tags_of(bb) and streaminfo(ba)["md5"] == streaminfo(bb)["md5"]:
                audio += 1
            else:
                problems.append("an audio file's tags, pictures or MD5 differ")
            vendor += vendor_of(ba) == vendor_of(bb)
            pics += len(tags_of(bb)[1])
    return problems, same, audio, vendor, pics


def compare_folder(zpath, out):
    """A folder download of a ZIP release against the ZIP: the same as compare_zip, the folder named after the ZIP
    and holding its members without their top folder."""
    orig = zip_files(zpath)
    top = zip_top(orig)
    rel = {(n.split("/", 1)[1] if top else n): n for n in orig}
    new = files_under(out)
    problems = []
    if out.name != Path(zpath).stem:
        problems.append("folder name differs from the ZIP's")
    if set(rel) != new:
        problems.append(f"files differ: {len(set(rel) - new)} missing, {len(new - set(rel))} extra")
    same, audio, vendor, pics = 0, 0, 0, 0
    with zipfile.ZipFile(zpath) as zo:
        for r in set(rel) & new:
            data = (out / r).read_bytes()
            a = zo.getinfo(rel[r])
            if not is_audio(r):
                if (a.CRC, a.file_size) == (zlib.crc32(data), len(data)):
                    same += 1
                else:
                    problems.append(f"a {Path(r).suffix} file differs")
                continue
            ba, bb = flac_blocks(zo.read(rel[r])), flac_blocks(data)
            if tags_of(ba) == tags_of(bb) and streaminfo(ba)["md5"] == streaminfo(bb)["md5"]:
                audio += 1
            else:
                problems.append("an audio file's tags, pictures or MD5 differ")
            vendor += vendor_of(ba) == vendor_of(bb)
            pics += len(tags_of(bb)[1])
    if empty_dirs(out):
        problems.append("empty folders left")
    return problems, same, audio, vendor, pics


# ---------------------------------------------------------------------------------------------------------------
# Inputs


class Inputs:
    pass


def sample_info(zpath):
    with zipfile.ZipFile(zpath) as z:
        infos = [i for i in z.infolist() if not i.is_dir()]
        audio = [i for i in infos if is_audio(i.filename)]
        bits = set()
        for i in audio[:1]:
            with z.open(i) as f:
                head = f.read(42)
            if head[:4] == b"fLaC":
                bits.add((((head[8 + 12] & 1) << 4) | (head[8 + 13] >> 4)) + 1)
        return {
            "path": zpath,
            "size": zpath.stat().st_size,
            "logs": [i.filename for i in infos if i.filename.lower().endswith(".log")],
            "audio": [i.filename for i in audio],
            "stored": [i.filename for i in audio if i.compress_type == zipfile.ZIP_STORED],
            "deflated": [i.filename for i in audio if i.compress_type == zipfile.ZIP_DEFLATED],
            "bits": bits,
            "names": [i.filename for i in infos],
        }


def synth_release(folder, artist, title, tracks, seed, seconds=4):
    """A made-up digital release: FLAC tracks of noise with tags."""
    folder.mkdir(parents=True, exist_ok=True)
    rng = random.Random(seed)
    for n in range(1, tracks + 1):
        raw = rng.randbytes(44100 * 4 * seconds)
        out = folder / f"{n:02d} - Part {n}.flac"
        cmd = [
            "flac", "-s", "-f", "--force-raw-format", "--endian=little", "--sign=signed", "--channels=2",
            "--bps=16", "--sample-rate=44100", f"-TARTIST={artist}", f"-TALBUM={title}", f"-TALBUMARTIST={artist}",
            f"-TTITLE=Part {n}", f"-TTRACKNUMBER={n}", "-o", out, "-",
        ]
        subprocess.run([str(c) for c in cmd], input=raw, check=True, capture_output=True)


def extract(zpath, member, out):
    out.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(zpath) as z, z.open(member) as src, open(out, "wb") as dst:
        shutil.copyfileobj(src, dst, 1 << 20)


def prepare_inputs():
    i = Inputs()
    base = ARGS.scratch / "inputs"
    if ARGS.fresh and base.exists():
        shutil.rmtree(base)
    base.mkdir(parents=True, exist_ok=True)
    cds = sorted((sample_info(p) for p in (ARGS.samples / "cd").glob("*.zip")), key=lambda s: s["size"])
    digs = sorted((sample_info(p) for p in (ARGS.samples / "digital").glob("*.zip")), key=lambda s: s["size"])
    need(len(cds) >= 2 and digs, "the samples are missing")
    i.cds, i.digs = cds, digs
    i.s = next(s for s in cds if s["logs"])  # the smallest CD sample with a log
    i.s2 = next(s for s in cds if s["logs"] and s is not i.s)
    i.d24 = next(s for s in digs if 24 in s["bits"])
    i.d16 = next(s for s in digs if 16 in s["bits"])
    i.dbig = next(s for s in reversed(digs) if s is not i.d24 and s is not i.d16)
    log(
        f"samples: {len(cds)} CD, {len(digs)} digital; S {i.s['size'] >> 20} MiB ({len(i.s['audio'])} tracks), "
        f"S2 {i.s2['size'] >> 20} MiB, 24-bit {i.d24['size'] >> 20} MiB, 16-bit {i.d16['size'] >> 20} MiB"
    )
    s_top = zip_top(i.s["names"])

    # The fixtures.
    i.fixtures = base / "fixtures"
    if not (i.fixtures / ".done").exists():
        shutil.rmtree(i.fixtures, ignore_errors=True)
        presets = ["tracks-flac8-eac", "image-flac0-eac", "flac-20-bit", "wavpack-hybrid"]
        run([ARGS.bin / "szn-fixtures", i.fixtures] + presets)
        (i.fixtures / ".done").touch()
    i.fix_lib = base / "fixtures-lib"
    if not (i.fix_lib / ".done").exists():
        shutil.rmtree(i.fix_lib, ignore_errors=True)
        for name in ["tracks-flac8-eac", "image-flac0-eac"]:
            shutil.copytree(i.fixtures / name, i.fix_lib / name)
        (i.fix_lib / ".done").touch()

    # n2: a WavPack copy of S (in its library), and a renamed, retagged copy of S's tracks without log, cue or scans
    # (outside its library).
    i.n2_lib = base / "n2-lib"
    i.orphan = base / "n2-orphan" / "Some Renamed Folder"
    if not (base / "n2.done").exists():
        for d in [i.n2_lib, i.orphan.parent]:
            shutil.rmtree(d, ignore_errors=True)
        wv = i.n2_lib / "WavPack Copy"
        wv.mkdir(parents=True)
        i.orphan.mkdir(parents=True)
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            for k, m in enumerate(sorted(i.s["audio"]), 1):
                f = Path(tmp) / "t.flac"
                extract(i.s["path"], m, f)
                o = i.orphan / f"renamed {k:02d}.flac"
                shutil.copy(f, o)
                run(["metaflac", "--remove-all-tags", f"--set-tag=TITLE=Renamed {k}", "--set-tag=ARTIST=Someone", o])
                run(["metaflac", "--remove", "--block-type=PADDING", "--dont-use-padding", o])
                run(["metaflac", "--add-padding=12345", o])
                w = Path(tmp) / "t.wav"
                run(["flac", "-d", "-s", "-f", "-o", w, f])
                run(["wavpack", "-q", "-y", w, "-o", wv / f"{k:02d}.wv"])
        (base / "n2.done").touch()

    # c2: another version of S's release: the same files with the audio moved by 30 samples (so the log no longer
    # binds), the same TOC.
    i.c2_lib = base / "c2-lib"
    i.shifted = i.c2_lib / "Shifted Copy"
    if not (base / "c2.done").exists():
        shutil.rmtree(i.c2_lib, ignore_errors=True)
        i.shifted.mkdir(parents=True)
        with zipfile.ZipFile(i.s["path"]) as z:
            for name in i.s["names"]:
                rel = name.split("/", 1)[1] if s_top else name
                if not is_audio(name):
                    out = i.shifted / rel
                    out.parent.mkdir(parents=True, exist_ok=True)
                    with z.open(name) as src, open(out, "wb") as dst:
                        shutil.copyfileobj(src, dst)
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            raws, rels = [], []
            for m in sorted(i.s["audio"]):
                f = Path(tmp) / "t.flac"
                extract(i.s["path"], m, f)
                r = run(["flac", "-d", "-c", "-s", "--force-raw-format", "--endian=little", "--sign=signed", f])
                raws.append(r.stdout)
                rels.append(m.split("/", 1)[1] if s_top else m)
            shift = 30 * 4
            disc = b"".join(raws)
            disc = disc[shift:] + bytes(shift)
            pos = 0
            for raw, rel in zip(raws, rels):
                part = disc[pos : pos + len(raw)]
                pos += len(raw)
                out = i.shifted / rel
                out.parent.mkdir(parents=True, exist_ok=True)
                cmd = [
                    "flac", "-s", "-f", "--force-raw-format", "--endian=little", "--sign=signed", "--channels=2",
                    "--bps=16", "--sample-rate=44100", "-o", out, "-",
                ]
                subprocess.run([str(c) for c in cmd], input=part, check=True, capture_output=True)
        (base / "c2.done").touch()

    # c1: a copy of the 24-bit digital sample (its second import, from another key).
    i.c1_lib = base / "c1-lib"
    if not (base / "c1.done").exists():
        shutil.rmtree(i.c1_lib, ignore_errors=True)
        i.c1_lib.mkdir(parents=True)
        shutil.copy(i.d24["path"], i.c1_lib / i.d24["path"].name)
        (base / "c1.done").touch()
    i.c1_zip = i.c1_lib / i.d24["path"].name

    # Made-up releases: n5's (which c1 blocks), n1b's three, and a best-of holding S's first track.
    i.synth = base / "synthetic"
    i.r5 = i.synth / "Paper Lantern Harbor"
    i.e = [i.synth / f"Second Desk Session {k}" for k in (1, 2, 3)]
    i.bestof = i.synth / "Fictional Best Of Collection"
    if not (base / "synth.done").exists():
        shutil.rmtree(i.synth, ignore_errors=True)
        synth_release(i.r5, "Quiet Origami Circle", "Paper Lantern Harbor", 2, seed=5)
        for k, d in enumerate(i.e, 1):
            synth_release(d, "Desk Two Ensemble", f"Second Desk Session {k}", 1, seed=100 + k)
        synth_release(i.bestof, "Various Fictional Artists", "Fictional Best Of Collection", 2, seed=9)
        first = sorted(i.s["audio"])[0]
        f = i.bestof / "00 - Opening.flac"
        extract(i.s["path"], first, f)
        run(["metaflac", "--remove-all-tags", "--set-tag=TITLE=Opening", "--set-tag=TRACKNUMBER=0", f])
        # Renumber: the sample's track first.
        tracks = sorted(i.bestof.glob("*.flac"))
        for n, t in enumerate(tracks, 1):
            run(["metaflac", "--remove-tag=TRACKNUMBER", f"--set-tag=TRACKNUMBER={n}", t])
            t.rename(i.bestof / f"{n:02d} {t.name[3:]}")
        (base / "synth.done").touch()

    # Check 12: a made-up release with a cover file and no picture in its tracks.
    i.covered = base / "synthetic-cover" / "Velvet Kite Morning"
    i.cover_png = i.covered / "Cover.png"
    if not (base / "cover.done").exists():
        shutil.rmtree(i.covered.parent, ignore_errors=True)
        synth_release(i.covered, "Lantern Static Duo", "Velvet Kite Morning", 2, seed=12)
        i.cover_png.write_bytes(png_bytes(48, 32, seed=12))
        (base / "cover.done").touch()

    # Check 1: conversions of a stored track and a deflated track of CD samples, and of a 24-bit track.
    i.conv = base / "conversions"
    i.conv_src = []
    stored = next((s, m) for s in cds for m in sorted(s["stored"]))
    deflated = next((s, m) for s in cds for m in sorted(s["deflated"]))
    deep = (i.d24, sorted(i.d24["audio"])[0])
    for k, (s, m) in enumerate([stored, deflated, deep]):
        i.conv_src.append((k, s, m))
    if not (i.conv / ".done").exists():
        shutil.rmtree(i.conv, ignore_errors=True)
        for k, s, m in i.conv_src:
            d = i.conv / f"t{k}"
            d.mkdir(parents=True)
            orig = d / "extracted.flac"
            extract(s["path"], m, orig)
            moved = d / "moved" / "elsewhere" / "a renamed file.flac"
            moved.parent.mkdir(parents=True)
            shutil.copy(orig, moved)
            retag = d / "retagged-metaflac.flac"
            shutil.copy(orig, retag)
            run(["metaflac", "--remove-all-tags", "--set-tag=TITLE=Other Title", "--set-tag=ARTIST=Other", retag])
            gui = d / "rewritten-padding.flac"
            shutil.copy(orig, gui)
            run(["metaflac", "--remove", "--block-type=PADDING", "--dont-use-padding", gui])
            run(["metaflac", "--set-tag=COMMENT=rewritten", "--add-padding=65536", gui])
            wav = d / "converted.wav"
            run(["flac", "-d", "-s", "-f", "-o", wav, orig])
            run(["flac", "-0", "-s", "-f", "-o", d / "reencoded-0.flac", wav])
            run(["flac", "-8", "-s", "-f", "-o", d / "reencoded-8.flac", wav])
            run(["wavpack", "-q", "-y", wav, "-o", d / "converted.wv"])
            run(["flac", "-d", "-s", "-f", "--force-aiff-format", "-o", d / "converted.aiff", orig])
            run(["ffmpeg", "-v", "error", "-y", "-i", wav, "-c:a", "alac", d / "converted.m4a"])
            run(["wvunpack", "-q", "-y", d / "converted.wv", "-o", d / "back-from-wv.wav"])
            run(["flac", "-s", "-f", "-o", d / "back-from-wavpack.flac", d / "back-from-wv.wav"])
            (d / "back-from-wv.wav").unlink()
            run(["flac", "-s", "-f", "-o", d / "back-from-aiff.flac", d / "converted.aiff"])
            run(["ffmpeg", "-v", "error", "-y", "-i", d / "converted.m4a", "-c:a", "flac", d / "back-from-alac.flac"])
        (i.conv / ".done").touch()
    log("inputs ready")
    return i


# ---------------------------------------------------------------------------------------------------------------
# Imports


def import_release(node, path, *flags, sign=True, timeout=3600):
    """`szn import` with review; signs unless blocked. Returns (review, signed or None)."""
    p = node.szn_raw("import", path, *flags, timeout=timeout)
    if p.returncode not in (0, 3):
        raise Fail(f"{node.name}: import {path}: exit {p.returncode}: {p.stderr.decode(errors='replace')[-600:]}")
    review = json.loads(p.stdout.decode())
    if review.get("blocked") or not sign:
        return review, None
    signed = node.szn("import", "--sign", str(review["id"]))
    return review, signed


def record_of(node, entry):
    v = node.szn("show", entry)
    return v["records"][entry], v


def has_record(node, entry):
    try:
        node.szn("show", entry)
        return True
    except Fail:
        return False


def search(node, q):
    return node.szn("search", q, "--limit", "200")


def found(node, q, entry=None, version=None):
    hits = search(node, q)
    return any((entry and h["entry"] == entry) or (version and h["version"] == version) for h in hits)


def download(node, target, *flags, wait=True, timeout=3600):
    if wait:
        return node.szn("get", target, *flags, "--wait", timeout=timeout)
    return node.szn("get", target, *flags)


def downloads(node):
    return node.szn("downloads")["downloads"]


def job(node, jid):
    for d in downloads(node):
        if d["id"] == jid:
            return d
    raise Fail(f"{node.name}: no download {jid}")


def wait_job(node, jid, timeout=3600):
    def done():
        d = job(node, jid)
        if d["state"] in ("failed", "cancelled"):
            raise Fail(f"{node.name}: download {jid} {d['state']}: {d.get('error')}")
        return d if d["state"] == "done" else None

    return wait_for(f"{node.name} download {jid}", done, timeout, every=1.0)


def sources(d):
    return {s["peer"]: s["pieces"] for s in d.get("sources") or [] if s["pieces"] > 0}


# ---------------------------------------------------------------------------------------------------------------
# The run


class Ctx:
    pass


def phase_a(c, i):
    """boot, n1, m, n2: n1 imports everything; m mirrors n1; n2 scans its copies."""
    boot = Node("boot")
    boot.init()
    boot.config()
    boot.start()
    ARGS.boot_addr = boot.p2p_addr()
    log(f"bootstrap address {ARGS.boot_addr}")
    n1, m, n2 = Node("n1"), Node("m"), Node("n2")
    for n in (n1, m, n2):
        n.init()
    n1.config(upload_rate=SLOW_UPLOAD)
    n2.config(upload_rate=SLOW_UPLOAD)
    m.config()
    start_all([n1, m, n2])
    m.szn("follow", n1.key)
    m.szn("trust", n1.key, "--reason", "mirror test")
    m.szn("mirror", "on")

    # Library folders (n1: every sample and the fixtures; n2: the WavPack copy).
    with concurrent.futures.ThreadPoolExecutor(4) as ex:
        jobs = [
            ex.submit(n1.szn, "library", "add", ARGS.samples, "--share", timeout=7200),
            ex.submit(n1.szn, "library", "add", i.fix_lib, "--share"),
            ex.submit(n2.szn, "library", "add", i.n2_lib, "--share", timeout=3600),
        ]
        for j in jobs:
            j.result()
    st = n1.szn("library", "status")
    log(f"n1 library: {json.dumps(st)[:400]}")

    # n1 imports every sample (S first), the fixtures, and the refused fixtures.
    c.reviews, c.signed = {}, {}

    def imp(path, *flags):
        r, s = import_release(n1, path, *flags)
        c.reviews[str(path)] = r
        c.signed[str(path)] = s
        log(f"n1 imported {Path(path).suffix or 'folder'} ({len(r.get('files', []))} files): "
            f"{'blocked' if s is None else s['entry'][:12]}")
        return r, s

    imp(i.s["path"])
    with concurrent.futures.ThreadPoolExecutor(3) as ex:
        futs = [ex.submit(imp, s["path"]) for s in i.cds if s is not i.s]
        futs += [ex.submit(imp, s["path"]) for s in i.digs]
        futs += [ex.submit(imp, i.fix_lib / "tracks-flac8-eac"), ex.submit(imp, i.fix_lib / "image-flac0-eac")]
        futs += [ex.submit(imp, i.fixtures / "flac-20-bit"), ex.submit(imp, i.fixtures / "wavpack-hybrid")]
        for f in futs:
            f.result()
    c.s_entry = c.signed[str(i.s["path"])]["entry"]
    c.s_version = c.signed[str(i.s["path"])]["version"]
    c.n1, c.m, c.n2, c.boot = n1, m, n2, boot


def check_11(c, i):
    """Import review: every file shown; the ripper's plain paths in EAC logs (no user name in them) not highlighted."""
    every, paths, logs_seen = 0, 0, 0
    problems = []
    for s in i.cds + i.digs:
        r = c.reviews[str(s["path"])]
        names = s["names"]
        top = zip_top(names)
        want = {n.split("/", 1)[1] if top else n for n in names}
        have = {f["path"] for f in r["files"] if f.get("path")}
        if want == have:
            every += 1
        else:
            problems.append(f"{len(want - have)} members not shown, {len(have - want)} extra")
        for lg in [f["path"] for f in r["files"] if f.get("role") == "log"]:
            logs_seen += 1
            held = any(":\\" in x for x in r.get("texts", {}).get(lg, []))
            marked = [x["message"] for x in r["findings"] if x["severity"] == "highlight" and x.get("file") == lg
                      and ":\\" in x["message"]]
            if held and not marked:
                paths += 1
            else:
                problems.append(f"{lg}: " + (f"paths highlighted {marked[:2]}" if marked else "no path in the log"))
    n = len(i.cds) + len(i.digs)
    ok = every == n and paths == logs_seen and logs_seen >= len(i.cds)
    result(11, ok, f"{every}/{n} imports list every member of their ZIP; {paths}/{logs_seen} logs hold the ripper's "
           f"paths without highlighting them" + (f"; problems: {problems[:3]}" if problems else ""))


def check_1(c, i):
    """Same audio: conversions keep their pcm_id; log CRCs match; 20-bit and hybrid refused."""
    n1 = c.n1
    total, ok_n, crc_ok, crc_n, bad = 0, 0, 0, 0, []
    for k, s, m in i.conv_src:
        r = c.reviews[str(s["path"])]
        entry = c.signed[str(s["path"])]["entry"]
        top = zip_top(s["names"])
        rel = m.split("/", 1)[1] if top else m
        want = next(t["pcm_id"] for t in r["tracks"] if t["file"] == rel)
        d = i.conv / f"t{k}"
        files = [("in its ZIP", ["whois", s["path"], "--member", m])]
        for f in sorted(p for p in d.rglob("*") if p.is_file()):
            files.append((str(f.relative_to(d)), ["whois", f]))
        for what, args in files:
            total += 1
            v = n1.szn(*args, "--no-lookup")
            t = v["tracks"]
            if len(t) == 1 and t[0]["pcm_id"] == want and any(x["entry"] == entry for x in t[0]["records"]):
                ok_n += 1
            else:
                bad.append(f"t{k} {what}")
            for rec in (t[0]["records"] if t else []):
                for lg in rec.get("logs", []):
                    if "this_file" in lg:
                        crc_n += 1
                        crc_ok += bool(lg["this_file"]["ok"] and lg["this_file"]["checks"])
    # Every track of every CD sample: the log binds to the record's values.
    tracks_checked, logs_ok, cd_logs = 0, 0, 0
    for s in i.cds:
        entry = c.signed[str(s["path"])]["entry"]
        v = n1.szn("log", entry)
        for lg in v["logs"]:
            cd_logs += 1
            b = lg.get("binding") or {}
            tracks_checked += len({x["track"] for x in b.get("checks", [])})
            logs_ok += bool(b.get("ok"))
    refused = [
        c.reviews[str(i.fixtures / n)].get("blocked") is True and c.signed[str(i.fixtures / n)] is None
        for n in ("flac-20-bit", "wavpack-hybrid")
    ]
    ok = ok_n == total and crc_ok == crc_n and logs_ok == cd_logs == len(i.cds) and all(refused)
    result(1, ok, f"{ok_n}/{total} files (3 tracks: as in the ZIP, extracted, moved, retagged, padding rewritten, "
           f"FLAC -0/-8, WavPack, WAV, AIFF, ALAC and back) keep their pcm_id and show the record; log CRC matches "
           f"the file's audio {crc_ok}/{crc_n}; CD logs bound {logs_ok}/{cd_logs} ({tracks_checked} tracks); "
           f"20-bit FLAC and WavPack hybrid refused: {sum(refused)}/2" + (f"; failed: {bad[:5]}" if bad else ""))


def check_2(c, i):
    """Orphan: n2 finds n1's record through the mirror with n1 offline, then through a followed key."""
    n1, m, n2 = c.n1, c.m, c.n2
    wait_for("m to hold n1's record of S", lambda: has_record(m, c.s_entry), 300, on_retry=m.sync)
    wait_for("m to hold every n1 record", lambda: all(has_record(m, s["entry"]) for s in c.signed.values() if s),
             300, on_retry=m.sync)
    log("n1 stops (offline for check 2)")
    n1.stop()
    try:
        orphan_lookups(c, i)
    finally:
        log("n1 starts again")
        n1.start()


def orphan_lookups(c, i):
    m, n2 = c.m, c.n2
    track = sorted(i.orphan.glob("*.flac"))[0]
    v = wait_for(
        "n2's whois to find the record",
        lambda: (lambda v: v if any(r["entry"] == c.s_entry for r in v["tracks"][0]["records"]) else None)(
            n2.szn("whois", track)),
        180, every=5,
    )
    rec = next(r for r in v["tracks"][0]["records"] if r["entry"] == c.s_entry)
    steps = (v.get("lookups") or {}).get("steps", [])
    via = [(s.get("via"), s.get("peer") == m.peer_id, s.get("stored")) for s in steps if s.get("stored")]
    logs = rec.get("logs", [])
    unknown = rec["author"].get("class") == "unknown"
    log_ok = bool(logs) and all(lg.get("this_file", {}).get("ok") for lg in logs) and all(
        lg.get("score") is not None for lg in logs)
    part1 = unknown and log_ok and any(from_m for _, from_m, _ in via)
    # Part 2: n2 follows m (which trusts n1); n1 is still offline.
    n2.szn("follow", m.key)
    other = next(s["entry"] for k, s in c.signed.items() if s and s["entry"] != c.s_entry)

    def trusted_now():
        w = n2.szn("whois", track, "--no-lookup")
        r = next((r for r in w["tracks"][0]["records"] if r["entry"] == c.s_entry), None)
        return r and r["author"].get("class") == "trusted" and has_record(n2, other) and r

    r2 = wait_for("n2 to sync n1's feed from m", trusted_now, 300, on_retry=n2.sync)
    held = sum(1 for s in c.signed.values() if s and has_record(n2, s["entry"]))
    part2 = bool(r2) and all(lg.get("this_file", {}).get("ok") for lg in r2.get("logs", []))
    result(2, part1 and part2,
           f"whois on a renamed, retagged copy (no log, cue or scans) finds n1's record as an unknown signer with "
           f"{len(logs)} log(s), score {[lg.get('score') for lg in logs]}, log CRC of this file "
           f"{'matching' if log_ok else 'NOT matching'}, through {via} (m is the mirror); n1 offline and n2 "
           f"following m: n1 is trusted and n2 holds {held}/{sum(1 for s in c.signed.values() if s)} of n1's records")


def phase_b(c, i):
    """c1, c2, n3, n4, n5, n1b."""
    c1, c2, n3, n4, n5 = Node("c1"), Node("c2"), Node("n3"), Node("n4"), Node("n5")
    n1b = Node("n1b")
    for n in (c1, c2, n3, n4, n5):
        n.init()
        n.config()
    n1b.init(root_key=c.n1.root_key, label="second computer")
    n1b.config()
    start_all([c1, c2, n3, n4, n5, n1b])
    # n2 trusts n1 through m (check 2 does this too), so it announces and serves S's version.
    c.n2.szn("follow", c.m.key)
    c.c1, c.c2, c.n3, c.n4, c.n5, c.n1b = c1, c2, n3, n4, n5, n1b
    c1.szn("profile", "set", "--name", "Curator One")
    c2.szn("profile", "set", "--name", "Curator Two")
    c1.szn("trust", c.n1.key, "--reason", "good rips")
    c2.szn("trust", n5.key, "--reason", "new circle")
    c2.szn("trust", c.n1.key, "--reason", "good rips")
    c1.szn("library", "add", i.c1_lib, "--share", timeout=3600)
    # n1 serves the release with a cover file (check 12) from a library folder.
    c.n1.szn("library", "add", i.covered.parent, "--share")
    c2.szn("library", "add", i.c2_lib, "--share", timeout=3600)
    with concurrent.futures.ThreadPoolExecutor(4) as ex:
        a = ex.submit(import_release, c1, i.c1_zip)
        b = ex.submit(import_release, c2, i.shifted)
        r5 = ex.submit(import_release, n5, i.r5, "--digital", "--store", "Fictional Store",
                       "--set", "title=Paper Lantern Harbor", "--set", "artist=Quiet Origami Circle")
        e1 = ex.submit(import_release, n1b, i.e[0], "--digital", "--store", "Fictional Store",
                       "--set", "title=Second Desk Session 1", "--set", "artist=Desk Two Ensemble")
        e2 = ex.submit(import_release, n1b, i.e[1], "--digital", "--store", "Fictional Store",
                       "--set", "title=Second Desk Session 2", "--set", "artist=Desk Two Ensemble")
        bo = ex.submit(import_release, c.n1, i.bestof, "--digital", "--store", "Fictional Store",
                       "--set", "title=Fictional Best Of Collection", "--set", "artist=Various Fictional Artists")
        cv = ex.submit(import_release, c.n1, i.covered, "--digital", "--store", "Fictional Store",
                       "--set", "title=Velvet Kite Morning", "--set", "artist=Lantern Static Duo")
        c.c1_d24 = a.result()[1]
        c.c2_shifted = b.result()[1]
        c.r5 = r5.result()[1]
        c.e1, c.e2 = e1.result()[1], e2.result()[1]
        c.bestof = bo.result()[1]
        c.covered_review, c.covered = cv.result()
    need(all([c.c1_d24, c.c2_shifted, c.r5, c.e1, c.e2, c.bestof, c.covered]), "an import of phase B was blocked")
    for n in (n3, n4, n5):
        n.szn("follow", c1.key)
    n3.szn("follow", c2.key)
    log("phase B nodes set up")


def check_3_4(c, i):
    """Swarm (n3 from n1's ZIP and n2's WavPack copy) and partial seeding (n4 joins while n3 downloads)."""
    n1, n2, n3, n4 = c.n1, c.n2, c.n3, c.n4
    for n in (n3, n4):
        wait_for(f"{n.name} to see S", lambda n=n: has_record(n, c.s_entry), 300, on_retry=n.sync)
    # n2 announces S's version once it trusts n1 (it follows m, which trusts n1).
    t0 = time.time()
    j3 = download(n3, c.s_version, wait=False)
    jid3 = j3["id"]

    def progressed():
        d = job(n3, jid3)
        if d["state"] != "running":
            return d
        return d if d.get("pieces_total") and d.get("pieces_done", 0) >= 0.2 * d["pieces_total"] else None

    d = wait_for("n3 to reach 20 %", progressed, 1800, every=0.5)
    log(f"n3 at {d.get('pieces_done')}/{d.get('pieces_total')} pieces after {time.time() - t0:.0f} s; n4 starts")
    joined_running = d["state"] == "running"
    j4 = download(n4, c.s_version, wait=False)
    d3 = wait_job(n3, jid3)
    d4 = wait_job(n4, j4["id"])
    t_total = time.time() - t0
    src3, src4 = sources(d3), sources(d4)
    # Check 4.
    from_n3 = src4.get(n3.peer_id, 0)
    result(4, joined_running and from_n3 > 0,
           f"n4 started while n3 was at {d.get('pieces_done')}/{d.get('pieces_total')} pieces and got {from_n3} "
           f"pieces from n3 (sources: n1 {src4.get(n1.peer_id, 0)}, n2 {src4.get(n2.peer_id, 0)}, "
           f"n3 {from_n3}, others {sum(v for k, v in src4.items() if k not in (n1.peer_id, n2.peer_id, n3.peer_id))})")
    # Check 3: both sources, and the result (a folder by default) against the original ZIP.
    out = Path(d3["output"])
    need(out.is_dir(), f"n3's output is not a folder: {out}")
    orig = zip_files(i.s["path"])
    problems, same_files, audio_ok, vendor_ok, pic_n = compare_folder(i.s["path"], out)
    scans = [n for n in orig if "/scans/" in ("/" + n.lower())]
    # The log CRCs against the new files (n3's whois on each rebuilt track).
    crc_ok, crc_n = 0, 0
    for name in sorted(n for n in files_under(out) if is_audio(n)):
        w = n3.szn("whois", out / name, "--no-lookup")
        for rec in w["tracks"][0]["records"]:
            if rec["entry"] != c.s_entry:
                continue
            for lg in rec.get("logs", []):
                crc_n += 1
                crc_ok += bool(lg.get("this_file", {}).get("ok"))
    n_audio = len([n for n in orig if is_audio(n)])
    # --zip: the ZIP as published.
    z = download(n3, c.s_version, "--zip", "--to", ARGS.scratch / "run" / "n3-zip")
    zout = Path(z["output"])
    zproblems, zsame, zaudio, _, _ = compare_zip(i.s["path"], zout)
    both = src3.get(n1.peer_id, 0) > 0 and src3.get(n2.peer_id, 0) > 0
    ok = both and not problems and audio_ok == n_audio and crc_ok == crc_n == n_audio and d3["state"] == "done" \
        and not zproblems and zaudio == n_audio
    result(3, ok,
           f"n3 got {sum(src3.values())} pieces: n1 {src3.get(n1.peer_id, 0)} (original ZIP), n2 "
           f"{src3.get(n2.peer_id, 0)} (WavPack), n4 {src3.get(n4.peer_id, 0)}; {t_total:.0f} s for both downloads; "
           f"a folder named after the ZIP: {out.name == i.s['path'].stem}, {len(files_under(out))}/{len(orig)} "
           f"members{' without the top folder' if zip_top(orig) else ''}; {same_files} other files byte-identical "
           f"({len(scans)} scans); {audio_ok}/{n_audio} audio files with tags, order, pictures ({pic_n}) and MD5 as "
           f"the original, vendor string {vendor_ok}/{n_audio}; log CRCs match the new files {crc_ok}/{crc_n}; "
           f"--zip: {zout.name == i.s['path'].name and 'same name' or 'OTHER NAME'}, top folder "
           f"{'kept' if 'top folder differs' not in zproblems else 'DIFFERENT'}, {len(zip_files(zout))}/{len(orig)} "
           f"members, {zsame} other files and {zaudio}/{n_audio} audio files as the original"
           + (f"; problems: {(problems + zproblems)[:4]}" if problems or zproblems else ""))
    c.n3_s_output = out


def versions_of(node, target):
    v = node.szn("show", target)
    return [x["version"] for x in v["versions"]], v


def check_5(c, i):
    """Curators: trust and block, notes reordering versions, metadata corrections, supersede and retract, priority,
    "also on"."""
    n1, c1, c2, n3, n5 = c.n1, c.c1, c.c2, c.n3, c.n5
    parts = []
    # Trust and block: c2 trusts n5; n3 sees n5's release; c1 blocks n5; n3 no longer does.
    r5 = c.r5["entry"]
    wait_for("n3 to find n5's release", lambda: found(n3, "Paper Lantern", entry=r5), 300, on_retry=n3.sync)
    c1.szn("block", c.n5.key, "--reason", "test")
    wait_for("n3 to hide n5's release", lambda: not found(n3, "Paper Lantern", entry=r5), 300, on_retry=n3.sync)
    s_title = c.reviews[str(i.s["path"])]["release"]["title"]
    s_found = found(n3, s_title, entry=c.s_entry)
    parts.append(("block", s_found, f"n5's release found while only c2 trusted n5, hidden once c1 blocked n5; "
                  f"n1's S found: {s_found}"))
    # Versions: n1's S (log bound) and c2's shifted copy (same TOC, log not bound) in one group.
    b_version = c.c2_shifted["version"]
    wait_for("n3 to group S with c2's copy", lambda: b_version in versions_of(n3, c.s_entry)[0], 300,
             on_retry=n3.sync)
    before, _ = versions_of(n3, c.s_entry)
    bad = c1.szn("note", c.s_version, "bad-rip", "--text", "test")
    wait_for("n3 to apply c1's bad_rip", lambda: versions_of(n3, c.s_entry)[0][-1] == c.s_version, 300,
             on_retry=n3.sync)
    after, page = versions_of(n3, c.s_entry)
    flagged = next(x for x in page["versions"] if x["version"] == c.s_version)["flagged"]
    parts.append(("bad_rip", before[0] == c.s_version and after[-1] == c.s_version and flagged,
                  f"order {[v[:8] for v in before]} -> {[v[:8] for v in after]} after c1's bad_rip (flagged)"))
    # Two curators disagree: c2 prefers S's version; c1 (first) wins, then c2 once it is put first.
    wait_for("c2 to hold n1's S", lambda: has_record(c2, c.s_entry), 300, on_retry=c2.sync)
    c2.szn("note", c.s_version, "preferred", "--text", "test")
    wait_for("n3 to hold c2's note", lambda: any(
        n.get("kind") == "preferred" for n in n3.szn("show", c.s_entry)["notes"]), 300, on_retry=n3.sync)
    first = versions_of(n3, c.s_entry)[0]
    n3.szn("following", "--order", c2.key, c1.key, json_out=False)
    second = versions_of(n3, c.s_entry)[0]
    n3.szn("following", "--order", c1.key, c2.key, json_out=False)
    parts.append(("priority", first[-1] == c.s_version and second[0] == c.s_version,
                  f"c1 (bad_rip) first: S's version ranks {first.index(c.s_version) + 1}/{len(first)}; c2 "
                  f"(preferred) first: {second.index(c.s_version) + 1}/{len(second)}"))
    # Metadata note: shown on the page, applied to tags only with --apply-corrections.
    new_album = "Corrected Fictional Album Title"
    c1.szn("note", c.s_version, "metadata", "--field", f"ALBUM={new_album}")
    wait_for("n3 to show the correction", lambda: record_of(n3, c.s_entry)[0]["shown"]["title"] == new_album, 300,
             on_retry=n3.sync)
    page = n3.szn("show", c.s_entry)
    meta = [n for n in page["notes"] if n.get("kind") == "metadata"]
    plain = download(n3, c.s_version, "--to", ARGS.scratch / "run" / "n3-plain")
    fixed = download(n3, c.s_version, "--to", ARGS.scratch / "run" / "n3-corrected", "--apply-corrections")

    def albums(folder):
        return {v for f in Path(folder).rglob("*.flac") for k, v in vorbis(flac_blocks(f)) if k == "ALBUM"}

    pa, fa = albums(plain["output"]), albums(fixed["output"])
    parts.append(("metadata", bool(meta) and meta[0].get("applied") and new_album not in pa and fa == {new_album},
                  f"note shown ({len(meta)}), page title {page['records'][c.s_entry]['shown']['title'] == new_album}; "
                  f"ALBUM without --apply-corrections changed: {new_album in pa}; with: {fa == {new_album}}"))
    # "Also on": the best-of holding S's first track stays its own album.
    bo = c.bestof["entry"]
    wait_for("n3 to hold the best-of", lambda: has_record(n3, bo), 300, on_retry=n3.sync)
    page = n3.szn("show", c.s_entry)
    also = [r["entry"] for a in page["also_on"] for r in a["records"]]
    bo_page = n3.szn("show", bo)
    separate = c.s_entry not in bo_page["records"] and bo not in page["records"]
    parts.append(("also on", bo in also and separate,
                  f"best-of listed under 'also on' of S: {bo in also}; separate groups: {separate}"))
    # Supersede and retract (n1).
    d16 = c.signed[str(i.d16["path"])]["entry"]
    _, sup = import_release(n1, i.d16["path"], "--supersedes", d16, "--set", "comment=re-imported for a test")
    wait_for("n3 to see the supersede", lambda: record_of(n3, d16)[0]["superseded_by"] == [sup["entry"]], 300,
             on_retry=n3.sync)
    old = record_of(n3, d16)[0]
    c.signed[str(i.d16["path"])] = sup
    d16_title = c.reviews[str(i.d16["path"])]["release"]["title"]
    hits = [h["entry"] for h in search(n3, d16_title)]
    n1.szn("retract", bo)
    wait_for("n3 to see the retract", lambda: record_of(n3, bo)[0]["retracted"], 300, on_retry=n3.sync)
    gone = not found(n3, "Fictional Best Of", entry=bo)
    parts.append(("supersede/retract", not old["visible"] and sup["entry"] in hits and d16 not in hits and gone,
                  f"superseded record hidden: {not old['visible']}, search shows the new one only: "
                  f"{sup['entry'] in hits and d16 not in hits}; retracted best-of gone from search: {gone}"))
    ok = all(p[1] for p in parts)
    result(5, ok, "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts))


def check_6(c, i):
    """Digital: store and original hashes, corroboration, 24 bits, a folder download and a ZIP without a top
    folder."""
    n3, n1, c1 = c.n3, c.n1, c.c1
    good, problems = 0, []
    for s in i.digs:
        r = c.reviews[str(s["path"])]["release"]
        tr = [t for d in r["discs"] for t in d["tracks"]]
        bits_ok = all(t["bits"] == 24 for t in tr) if 24 in s["bits"] else all(t["bits"] == 16 for t in tr)
        hashes = all(t.get("orig", {}).get("blake3") and t["orig"].get("size") for t in tr)
        dig = r.get("digital") or {}
        cont = r.get("container") or {}
        if r["kind"] == "digital" and dig.get("store") and hashes and bits_ok and not cont.get("root"):
            good += 1
        else:
            problems.append(f"kind {r['kind']}, store {dig.get('store')}, hashes {hashes}, bits {bits_ok}")
    d24 = c.signed[str(i.d24["path"])]
    wait_for("n3 to see c1's import", lambda: has_record(n3, c.c1_d24["entry"]), 300, on_retry=n3.sync)
    page = n3.szn("show", d24["entry"])
    v = next(x for x in page["versions"] if x["version"] == d24["version"])
    corroborated = v["trusted_authors"] >= 2 and c.c1_d24["entry"] in v["records"] and d24["entry"] in v["records"]
    # A folder by default (the ZIP has no top folder), then the ZIP as published.
    d = download(n3, d24["version"], "--to", ARGS.scratch / "run" / "n3-digital")
    out = Path(d["output"])
    problems_f, _, audio_f, _, pics_f = compare_folder(i.d24["path"], out)
    bits = [streaminfo(flac_blocks(f))["bits"] for f in out.rglob("*.flac")]
    n_audio = len(i.d24["audio"])
    z = download(n3, d24["version"], "--zip", "--to", ARGS.scratch / "run" / "n3-digital-zip")
    zout = Path(z["output"])
    problems_z, _, audio_z, _, _ = compare_zip(i.d24["path"], zout)
    no_top = zip_top(zip_files(zout)) is None
    src = sources(d)
    ok = good == len(i.digs) and corroborated and not problems_f and audio_f == n_audio and set(bits) == {24} and \
        pics_f > 0 and no_top and not problems_z and audio_z == n_audio
    result(6, ok,
           f"{good}/{len(i.digs)} digital imports with store, original file hashes and their bit depth"
           f"{'; ' + '; '.join(problems) if problems else ''}; 24-bit release: {v['trusted_authors']} trusted "
           f"authors ({len(v['records'])} records, c1's included: {corroborated}); n3's folder: named after the ZIP "
           f"{out.name == i.d24['path'].stem}, {len(files_under(out))}/{len(zip_files(i.d24['path']))} files, bits "
           f"{sorted(set(bits))}, {audio_f}/{n_audio} audio files with the original's tags, {pics_f} embedded "
           f"pictures and MD5; --zip: no top folder {no_top}, {len(zip_files(zout))} members, {audio_z}/{n_audio} "
           f"audio files as the original; pieces from c1 {src.get(c1.peer_id, 0)}, n1 {src.get(n1.peer_id, 0)}"
           + (f"; problems: {(problems_f + problems_z)[:4]}" if problems_f or problems_z else ""))


def check_7(c, i):
    """Image rips: the image fixture matches the tracks fixture; --layout image rebuilds an image whose log CRC
    matches."""
    n3 = c.n3
    tr = c.signed[str(i.fix_lib / "tracks-flac8-eac")]
    im = c.signed[str(i.fix_lib / "image-flac0-eac")]
    rt = c.reviews[str(i.fix_lib / "tracks-flac8-eac")]["release"]
    ri = c.reviews[str(i.fix_lib / "image-flac0-eac")]["release"]
    pt = [t["pcm_id"] for d in rt["discs"] for t in d["tracks"]]
    pi = [t["pcm_id"] for d in ri["discs"] for t in d["tracks"]]
    same = tr["version"] == im["version"] and pt == pi
    wait_for("n3 to see the fixture", lambda: has_record(n3, tr["entry"]), 300, on_retry=n3.sync)
    d = download(n3, tr["version"], "--record", tr["entry"], "--layout", "image", "--to",
                 ARGS.scratch / "run" / "n3-image")
    out = Path(d["output"])
    images = sorted(out.rglob("*.flac"))
    cues = sorted(out.rglob("*.cue"))
    need(len(images) == 1, f"{len(images)} FLAC files in the image rebuild")
    # The record's own cue (for the track files) is written too; the image gets a cue of its own name.
    image_cue = images[0].with_suffix(".cue")
    cue_ok = image_cue in cues and images[0].name in image_cue.read_text(errors="replace")
    crc = pcm_crc(images[0])
    fixture_crc = pcm_crc(next((i.fix_lib / "image-flac0-eac").rglob("*.flac")))
    logtext = next((i.fix_lib / "image-flac0-eac").rglob("*.log")).read_bytes()
    try:
        text = logtext.decode("utf-16") if logtext[:2] in (b"\xff\xfe", b"\xfe\xff") else logtext.decode()
    except UnicodeDecodeError:
        text = logtext.decode("latin-1")
    log_crcs = re.findall(r"Copy CRC\s*:?\s*([0-9A-Fa-f]{8})", text)
    match = f"{crc:08X}" in [x.upper() for x in log_crcs]
    result(7, same and match and cue_ok and crc == fixture_crc,
           f"image fixture and tracks fixture: same version {tr['version'] == im['version']}, same {len(pi)} "
           f"pcm_ids {pt == pi}; n3's --layout image rebuild of the tracks record: {len(images)} image with its own "
           f"cue {cue_ok} ({len(cues)} cues with the record's), CRC32 {crc:08X} (fixture image {fixture_crc:08X}), the image log's copy CRC {log_crcs} -> {'match' if match else 'NO MATCH'}")


def check_8(c, i):
    """Devices: n1 and n1b publish under one identity; revoking n1b keeps the listed entries only."""
    n1, n1b, n3 = c.n1, c.n1b, c.n3
    same_identity = n1b.key == n1.key
    e1, e2 = c.e1["entry"], c.e2["entry"]
    for e in (e1, e2):
        wait_for("n3 to see n1b's records", lambda e=e: has_record(n3, e), 300, on_retry=n3.sync)
    authors = {record_of(n3, e)[0]["author"]["key"] for e in (e1, e2, c.s_entry)}
    both = authors == {n1.key}
    r3, _ = import_release(n1b, i.e[2], "--digital", "--store", "Fictional Store",
                           "--set", "title=Second Desk Session 3", "--set", "artist=Desk Two Ensemble", sign=False)
    n1.szn("device", "revoke", n1b.device, "--root-key", n1.root_key, "--keep", e1)
    after = []
    try:
        e3 = n1b.szn("import", "--sign", str(r3["id"]))["entry"]
        after.append("signed a release")
    except Fail as e:
        e3 = None
        after.append(f"refused to sign a release ({str(e)[-80:]})")
    try:
        n1b.szn("retract", e1)
        after.append("signed a retract of the kept entry")
    except Fail as e:
        after.append(f"refused to retract ({str(e)[-80:]})")

    def settled():
        return has_record(n3, e1) and not has_record(n3, e2)

    wait_for("n3 to drop n1b's unkept entries", settled, 300, on_retry=n3.sync)
    # Give the retract and e3 time to arrive if they are relayed at all.
    for _ in range(3):
        n3.sync()
    e1_rec = record_of(n3, e1)[0]
    e1_ok = e1_rec["visible"] and not e1_rec["retracted"]
    e2_gone = not has_record(n3, e2) and not found(n3, "Second Desk Session 2", entry=e2)
    e3_gone = e3 is None or (not found(n3, "Second Desk Session 3", entry=e3) and not has_record(n3, e3))
    still_n1 = has_record(n3, c.s_entry)
    ok = same_identity and both and e1_ok and e2_gone and e3_gone and still_n1
    result(8, ok,
           f"n1b joined n1's identity: {same_identity}; n3 sees records signed on both computers under one author: "
           f"{both}; after revoking n1b keeping one entry: kept entry visible {e1_rec['visible']}, not retracted by "
           f"the revoked device's retract {not e1_rec['retracted']}; unkept entry gone {e2_gone}; entry signed "
           f"after the revoke not shown {e3_gone}; n1's own records still there {still_n1}; after the revoke n1b "
           f"{' and '.join(after)}")


KATA = (0x30A1, 0x30F6)


def kata_to_hira(s):
    return "".join(chr(ord(ch) - 0x60) if KATA[0] <= ord(ch) <= KATA[1] else ch for ch in s)


def hira_to_kata(s):
    return "".join(chr(ord(ch) + 0x60) if 0x3041 <= ord(ch) <= 0x3096 else ch for ch in s)


def half_width(s):
    """Full-width ASCII and katakana to their half-width forms."""
    table = {}
    for cp in range(0xFF61, 0xFFA0):
        table[unicodedata.normalize("NFKC", chr(cp))] = chr(cp)
    out = []
    for ch in s:
        if 0xFF01 <= ord(ch) <= 0xFF5E:
            out.append(chr(ord(ch) - 0xFEE0))
        elif ch in table:
            out.append(table[ch])
        else:
            base = unicodedata.normalize("NFD", ch)
            if len(base) == 2 and base[0] in table and base[1] in ("゙", "゚"):
                out.append(table[base[0]] + ("ﾞ" if base[1] == "゙" else "ﾟ"))
            else:
                out.append(ch)
    return "".join(out)


def full_width(s):
    return "".join(chr(ord(ch) + 0xFEE0) if 0x21 <= ord(ch) <= 0x7E else ch for ch in s)


def is_cjk(ch):
    o = ord(ch)
    return 0x3040 <= o <= 0x30FF or 0x3400 <= o <= 0x9FFF or 0xFF66 <= o <= 0xFF9F


def check_9(c, i):
    """Search: titles by 2-character and longer queries, hiragana or katakana, full or half width, Latin title."""
    n3 = c.n3
    asked, hit, kinds, misses = 0, 0, {}, []
    jp_kinds = {"2 chars", "longer", "katakana as hiragana", "half-width katakana", "hiragana as katakana"}
    for s in i.cds + i.digs:
        sig = c.signed[str(s["path"])]
        if not sig:
            continue
        entry = sig["entry"]
        rel = c.reviews[str(s["path"])]["release"]
        wait_for("n3 to hold n1's records", lambda: has_record(n3, entry), 300, on_retry=n3.sync)
        qs = []
        for field in ("title", "artist"):
            text = rel.get(field) or ""
            runs = re.findall(r"[\u3040-\u30ff\u3400-\u9fff\uff66-\uff9f]+", text)
            for r in runs[:1]:
                if len(r) >= 2:
                    qs.append(("2 chars", r[:2]))
                if len(r) >= 4:
                    qs.append(("longer", r[: min(len(r), 6)]))
            kana = re.findall(r"[\u30a1-\u30f6\u30fc]{2,}", text)
            if kana:
                qs.append(("katakana as hiragana", kata_to_hira(kana[0])))
                qs.append(("half-width katakana", half_width(kana[0])))
            hira = re.findall(r"[\u3041-\u3096]{2,}", text)
            if hira:
                qs.append(("hiragana as katakana", hira_to_kata(hira[0])))
            latin = re.findall(r"[A-Za-z0-9]{3,}", text)
            if latin:
                qs.append(("full-width Latin", full_width(latin[0])))
            fw = re.findall(r"[\uff10-\uff5a]{2,}", text)
            if fw:
                qs.append(("half-width Latin", half_width(fw[0])))
        if rel.get("title_latin"):
            qs.append(("Latin title", rel["title_latin"]))
        for kind, q in qs:
            asked += 1
            k = kinds.setdefault(kind, [0, 0])
            k[1] += 1
            if found(n3, q, entry=entry):
                hit += 1
                k[0] += 1
            else:
                misses.append(kind)
    jp = sum(v[1] for k, v in kinds.items() if k in jp_kinds)
    result(9, hit == asked and jp > 0,
           f"{hit}/{asked} queries found their record: " +
           ", ".join(f"{k} {v[0]}/{v[1]}" for k, v in sorted(kinds.items())) +
           (f"; missed: {misses[:6]}" if misses else ""))


def check_10(c, i):
    """Downloads: resume after kill -9 without fetching verified pieces again; cancel leaves nothing; not enough
    space refuses before starting."""
    n5, n1 = c.n5, c.n1
    s2 = c.signed[str(i.s2["path"])]
    wait_for("n5 to see S2", lambda: has_record(n5, s2["entry"]), 300, on_retry=n5.sync)
    parts = []
    j = download(n5, s2["version"], wait=False)
    jid = j["id"]
    d = wait_for("n5 to reach 25 %", lambda: (lambda d: d if d.get("pieces_total") and d.get("pieces_done", 0) >=
                                              0.25 * d["pieces_total"] else None)(job(n5, jid)), 1800, every=0.3)
    before, total = d["pieces_done"], d["pieces_total"]
    n5.kill9()
    log(f"n5 killed at {before}/{d['pieces_total']} pieces")
    n5.start()
    d = wait_job(n5, jid)
    resumed = d.get("resumed_pieces", 0)
    fetched_after = sum((s["pieces"] for s in d.get("sources") or []), 0)
    out_ok = Path(d["output"]).exists()
    parts.append(("resume", resumed >= before and out_ok and resumed + fetched_after <= total,
                  f"killed at {before} pieces; after restart {resumed} pieces resumed, {fetched_after} fetched "
                  f"(of {total}); output written {out_ok}"))
    # Cancel: a big release only n1 has (slow), cancelled after some pieces.
    big = c.signed[str(i.dbig["path"])]
    wait_for("n5 to see the big release", lambda: has_record(n5, big["entry"]), 300, on_retry=n5.sync)
    dl_before = tree(n5.dl)
    store = n5.dir / "net" / "downloads"
    j = download(n5, big["version"], wait=False)
    jid = j["id"]
    wait_for("n5 to fetch some pieces", lambda: job(n5, jid).get("pieces_done", 0) >= 5, 1800, every=0.5)
    mid = len(tree(store)) if store.exists() else 0
    n5.szn("downloads", "cancel", str(jid))
    st = wait_for("the cancel", lambda: (lambda d: d if d["state"] == "cancelled" else None)(job(n5, jid)), 120)
    left_store = sorted(tree(store)) if store.exists() else []
    left_store = [p for p in left_store if not p.endswith((".sqlite", ".sqlite-wal", ".sqlite-shm"))]
    new_files = sorted(tree(n5.dl) - dl_before)
    parts.append(("cancel", st["state"] == "cancelled" and not left_store and not new_files,
                  f"{mid} piece files before the cancel, {len(left_store)} after; new files in the download "
                  f"folder: {len(new_files)}"))
    # Not enough space: keep everything but a little free; a release must not start.
    n5.stop()
    free = free_bytes(n5.dl)
    n5.config(download_keep_free=max(free - (64 << 20), 0))
    n5.start()
    count = len(downloads(n5))
    dl_before = tree(n5.dl)
    p = n5.szn_raw("get", c.signed[str(i.d24["path"])]["version"])
    msg = p.stderr.decode(errors="replace").strip()
    refused = p.returncode != 0 and "space" in msg.lower()
    unchanged = len(downloads(n5)) == count and tree(n5.dl) == dl_before
    parts.append(("space", refused and unchanged, f"refused: {msg[-160:]!r}; nothing started or written: {unchanged}"))
    result(10, all(p[1] for p in parts), "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts))


EXTRA_ROLES = ("log", "cue", "playlist", "cover", "scan", "booklet", "other")


def extras_of(rel):
    """The release paths of a release's extras, by role."""
    return {f["path"]: f["role"] for f in rel["files"] if f.get("path") and f["role"] in EXTRA_ROLES}


def check_12(c, i):
    """Download layouts: a name template with an optional part, one track into its album's folder with the extras
    (and a second one beside it), a fixed folder without them, --extras/--no-extras/--skip, --embed-cover, and
    templates refused before anything starts."""
    n3, n4 = c.n3, c.n4
    run_dir = ARGS.scratch / "run"
    parts = []

    # A one-disc CD sample with a log, ripped as tracks, with no label in its record or its tags.
    def label_free(s):
        rel = c.reviews[str(s["path"])]["release"]
        if not c.signed.get(str(s["path"])) or rel.get("label") or len(rel["discs"]) != 1 or not s["logs"]:
            return False
        if (rel["discs"][0].get("cd") or {}).get("layout", "tracks") != "tracks":
            return False
        with zipfile.ZipFile(s["path"]) as z:
            for m in s["audio"]:
                with z.open(m) as f:
                    keys = {k for k, _ in vorbis(flac_blocks(f.read(8 << 20)))}
                if keys & {"LABEL", "ORGANIZATION", "PUBLISHER"}:
                    return False
        return True

    s = next((s for s in [i.s] + i.cds if label_free(s)), None)
    need(s is not None, "no CD sample without a label")
    sig, rel = c.signed[str(s["path"])], c.reviews[str(s["path"])]["release"]
    wait_for("n3 to see the sample", lambda: has_record(n3, sig["entry"]), 300, on_retry=n3.sync)
    tracks = rel["discs"][0]["tracks"]
    extras = extras_of(rel)

    # A name template whose label part is left out.
    out = run_dir / "n3-template"
    d = download(n3, sig["version"], "--name", "[%label%/]%albumartist% - %album%/%tracknum%. %track%", "--to", out)
    got = files_under(out)
    tops = {p.split("/")[0] for p in got}
    top = next(iter(tops)) if len(tops) == 1 else None
    audio = sorted(p for p in got if p.endswith(".flac"))
    names_ok = all(re.fullmatch(r"[^/]+/\d{2,}\. [^/]+\.flac", p) for p in audio)
    nums = sorted(int(Path(p).name.split(".")[0]) for p in audio)
    others = {p.split("/", 1)[1] for p in got if not p.endswith(".flac")}
    ok = top is not None and len(audio) == len(tracks) and names_ok and nums == sorted(t["n"] for t in tracks) and \
        others == set(extras) and not empty_dirs(out) and Path(d["output"]) == out / top
    parts.append(("template", ok, f"one album folder {top is not None}, {len(audio)}/{len(tracks)} tracks named "
                  f"'NN. title' {names_ok} directly in it, {len(others)}/{len(extras)} extras at their release "
                  f"paths, no label folder and no empty folder {not empty_dirs(out)}"))

    # --extras, --no-extras, --skip (the original layout).
    folder = rel["folder"]
    track_paths = {t["path"] for t in tracks}
    scan_dirs = sorted({p.split("/")[0] for p, r in extras.items() if r == "scan" and "/" in p})
    skips = [f"{scan_dirs[0]}/*"] if scan_dirs else []
    skips.append("*.m3u")

    def skipped(p):
        return (scan_dirs and p.lower().startswith(scan_dirs[0].lower() + "/")) or \
            any(x.lower().endswith(".m3u") for x in p.split("/"))

    cases = [
        ("--extras log,cue", ["--extras", "log,cue"], {p for p, r in extras.items() if r in ("log", "cue")}),
        ("--no-extras", ["--no-extras"], set()),
        (f"--skip {' --skip '.join(skips)}", [x for g in skips for x in ("--skip", g)],
         {p for p in extras if not skipped(p)}),
    ]
    for k, (what, flags, want) in enumerate(cases):
        o = run_dir / f"n3-extras-{k}"
        download(n3, sig["version"], *flags, "--to", o)
        have = files_under(o)
        expect = {f"{folder}/{p}" for p in track_paths | want}
        parts.append((what, have == expect, f"{len(have - expect)} files too many, {len(expect - have)} missing; "
                      f"{len(want)} of {len(extras)} extras"))

    # One track of a digital release into its album's folder: the extras come with it.
    d16 = c.signed[str(i.d16["path"])]
    rel16 = c.reviews[str(i.d16["path"])]["release"]
    wait_for("n4 to see the 16-bit release", lambda: has_record(n4, d16["entry"]), 300, on_retry=n4.sync)
    disc = rel16["discs"][0]
    t1, t2 = disc["tracks"][0], disc["tracks"][min(1, len(disc["tracks"]) - 1)]
    t3 = disc["tracks"][min(2, len(disc["tracks"]) - 1)]
    extras16 = extras_of(rel16)
    sizes16 = {f["path"]: f["size"] for f in rel16["files"] if f.get("path")}
    tpl = "%albumartist% - %album%/%tracknum%. %track%"
    out = run_dir / "n4-single"
    d = download(n4, d16["version"], "--track", f"{disc['n']}.{t1['n']}", "--name", tpl, "--to", out)
    album = Path(d["output"]).relative_to(out).as_posix()
    got = files_under(out)
    audio = [p for p in got if p.endswith(".flac")]
    root = (rel16.get("container") or {}).get("root")
    with zipfile.ZipFile(i.d16["path"]) as z:
        ba = flac_blocks(z.read(f"{root}/{t1['path']}" if root else t1["path"]))
    bb = flac_blocks(out / audio[0]) if len(audio) == 1 else []
    same = bool(bb) and tags_of(ba) == tags_of(bb) and streaminfo(ba)["md5"] == streaminfo(bb)["md5"]
    whole = sum(t["orig"]["size"] for t in disc["tracks"])
    bound = t1["orig"]["size"] + sum(sizes16[p] for p in extras16) + (2 << 20)
    ok = d["tracks"] == 1 and d["tracks_fetched"] == 1 and len(audio) == 1 and audio[0].startswith(album + "/") \
        and same and {p for p in got if p not in audio} == {f"{album}/{p}" for p in extras16} \
        and d["bytes_total"] <= bound
    parts.append(("one track", ok, f"{d['tracks_fetched']} track fetched, {len(audio)} written into the album "
                  f"folder with its tags, {len(pictures(bb))} pictures and MD5 as the original {same}, "
                  f"{len(got) - len(audio)}/{len(extras16)} extras; estimate {d['bytes_total'] >> 10} KiB "
                  f"(release {whole >> 10} KiB)"))
    if t2 is not t1:
        d = download(n4, f"track:{t2['pcm_id']}", "--name", tpl, "--to", out)
        ok = len(d["written"]) == 1 and d["written"][0].startswith(album + "/") and \
            d["written"][0].endswith(".flac") and set(d["unchanged"]) == {f"{album}/{p}" for p in extras16} and \
            len([p for p in files_under(out) if p.endswith(".flac")]) == 2
        parts.append(("a second track by its ID", ok, f"{len(d['written'])} file written, {len(d['unchanged'])} "
                      f"left as they were, {d['files_fetched']} files fetched"))

    # A fixed folder: no extras.
    out = run_dir / "n4-static"
    download(n4, d16["version"], "--track", f"{disc['n']}.{t3['n']}", "--name",
             "some_static_folder/%artist% - %track%", "--to", out)
    got = files_under(out)
    ok = len(got) == 1 and re.fullmatch(r"some_static_folder/[^/]+ - [^/]+\.flac", next(iter(got)))
    parts.append(("fixed folder", bool(ok), f"{len(got)} file written, in some_static_folder {bool(ok)}"))

    # --embed-cover on tracks without a picture.
    cov = c.covered
    wait_for("n4 to see the release with a cover", lambda: has_record(n4, cov["entry"]), 300, on_retry=n4.sync)
    png = i.cover_png.read_bytes()
    before = [pictures(flac_blocks(f)) for f in sorted(i.covered.glob("*.flac"))]
    d = download(n4, cov["version"], "--embed-cover", "--to", run_dir / "n4-cover", timeout=600)
    out = Path(d["output"])
    after = [pictures(flac_blocks(f)) for f in sorted(out.rglob("*.flac"))]
    md5 = [streaminfo(flac_blocks(f))["md5"] for f in sorted(out.rglob("*.flac"))]
    md5_src = [streaminfo(flac_blocks(f))["md5"] for f in sorted(i.covered.glob("*.flac"))]
    embedded = [p == [(3, "image/png", png)] for p in after]
    ok = not any(before) and len(after) == len(before) and all(embedded) and md5 == md5_src and \
        (out / i.cover_png.name).read_bytes() == png
    parts.append(("--embed-cover", ok, f"{sum(embedded)}/{len(before)} tracks without a picture got the cover "
                  f"as a front cover; notes {d['notes']}"))

    # Refused before anything starts.
    count, refused = len(downloads(n4)), []
    dest = run_dir / "n4-refused"
    for flags, want in [(["--name", "%album%"], "%disc%"), (["--name", "%nope%"], "%nope%"),
                        (["--zip", "--name", "x"], "zip")]:
        p = n4.szn_raw("get", cov["version"], *flags, "--to", dest)
        msg = p.stderr.decode(errors="replace").strip()
        refused.append(p.returncode != 0 and want in msg.lower())
        log(f"n4 get {' '.join(flags)}: exit {p.returncode}: {msg[-200:]}")
    nothing = len(downloads(n4)) == count and not (dest.exists() and files_under(dest))
    parts.append(("refusals", all(refused) and nothing, f"{sum(refused)}/{len(refused)} refused with the expected "
                  f"message; nothing started or written {nothing}"))
    result(12, all(p[1] for p in parts), "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts))


def on_terminal(cmd, answers, timeout=900, env=None):
    """Runs cmd with stdin, stdout and stderr on a new terminal (a pty) and answers its questions: for each (text,
    answer) in turn, waits for text in what was printed since the last answer, then types answer. Returns (exit code,
    everything printed, with what was typed as the terminal echoes it)."""
    master, slave = os.openpty()
    env = dict(os.environ, NO_COLOR="1", **(env or {}))
    p = subprocess.Popen([str(x) for x in cmd], stdin=slave, stdout=slave, stderr=slave, env=env,
                         start_new_session=True)
    os.close(slave)
    out, since, todo = b"", 0, list(answers)
    end = time.time() + timeout
    try:
        while True:
            if todo and todo[0][0].encode() in out[since:]:
                since = len(out)
                os.write(master, todo.pop(0)[1].encode())
            ready, _, _ = select.select([master], [], [], 0.2)
            if ready:
                try:
                    data = os.read(master, 65536)
                except OSError:  # EIO: the command closed the terminal
                    data = b""
                if not data:
                    break
                out += data
            elif p.poll() is not None:
                break
            if time.time() > end:
                raise Fail(f"{' '.join(map(str, cmd))[:200]}: no end after {timeout} s; printed: "
                           f"{out.decode(errors='replace')[-600:]}")
    finally:
        if p.poll() is None:
            p.kill()
        p.wait(60)
        os.close(master)
    if todo:
        raise Fail(f"{' '.join(map(str, cmd))[:200]}: never printed {todo[0][0]!r}; printed: "
                   f"{out.decode(errors='replace')[-600:]}")
    return p.returncode, out.decode(errors="replace").replace("\r\n", "\n")


def check_17(c, i):
    """Import from a folder that is not shared: without a terminal, a warning and the folder stays unshared;
    --share shares it; at a terminal, `y` shares it, and `n` or Enter do not; --no-share does not ask. Self-contained:
    its own node and synthetic rips (szn-fixtures), so `--checks 17` runs alone."""
    base = ARGS.scratch / "run" / "c17"
    shutil.rmtree(base, ignore_errors=True)
    gen = base / "gen"
    run([ARGS.bin / "szn-fixtures", gen, "tracks-internal-flac"])
    rip_src, zip_src = gen / "tracks-internal-flac", gen / "tracks-internal-flac.zip"
    n = Node("imp")
    n.init()
    n.config()
    n.start()
    parts, shown = [], {}

    def rip(where, name):
        d = base / where / name
        shutil.copytree(rip_src, d)
        return Path(os.path.realpath(d))

    def zip_in(where, name, others):
        d = base / where
        d.mkdir(parents=True, exist_ok=True)
        z = d / f"{name}.zip"
        shutil.copyfile(zip_src, z)
        for k in range(others):
            (d / f"other {k}.txt").write_text("made-up notes\n")
        return Path(os.path.realpath(z))

    def library_folder(where, share):
        d = base / where
        d.mkdir(parents=True, exist_ok=True)
        n.szn("library", "add", d, "--share" if share else "--no-share", "--no-scan")
        return Path(os.path.realpath(d))

    def sharing_of(folder):
        for f in n.szn("library", "list")["folders"]:
            if f["path"] == str(folder):
                return "shared" if f["shared"] else "not shared"
        return "not a library folder"

    def signed(text):
        return "Signed: record " in text

    # Without a terminal: a warning naming the folder and the flag; the folder stays unshared.
    a = rip("outside", "No Terminal")
    p = n.szn_raw("import", a, "--yes", json_out=False)
    err, out = p.stderr.decode(errors="replace"), p.stdout.decode(errors="replace")
    warn = [line for line in err.splitlines() if line.startswith("warning: ")]
    shown["no terminal (stderr)"] = "\n".join(warn)
    ok = (p.returncode == 0 and signed(out) and len(warn) == 1 and str(a) in warn[0] and "--share" in warn[0]
          and sharing_of(a) == "not a library folder" and "[y/N]" not in out)
    parts.append(("no terminal", ok, f"exit {p.returncode}, warning {warn}, {sharing_of(a)}"))

    # --share without a terminal: the ZIP's folder becomes a shared library folder, indexed by the sign.
    b = zip_in("shared-by-flag", "By Flag", 2)
    p = n.szn_raw("import", b, "--yes", "--share", json_out=False)
    err, out = p.stderr.decode(errors="replace"), p.stdout.decode(errors="replace")
    st = next((f for f in n.szn("library", "status")["folders"] if f["path"] == str(b.parent)), {})
    ok = (p.returncode == 0 and signed(out) and "warning" not in err and sharing_of(b.parent) == "shared"
          and (st.get("tracks") or 0) > 0)
    parts.append(("--share", ok, f"exit {p.returncode}, {sharing_of(b.parent)}, {st.get('tracks')} tracks indexed"))

    # At a terminal, in a library folder that is not shared: y shares it.
    lib_y = library_folder("lib-yes", False)
    cy = rip("lib-yes", "Answer Yes")
    q = f"Share the library folder {lib_y}? [y/N] "
    code, text = on_terminal([ARGS.szn, "--data-dir", n.dir, "import", cy, "--yes"], [(q, "y\n")])
    shown["terminal, library folder not shared, y"] = text
    ok = code == 0 and signed(text) and sharing_of(lib_y) == "shared" and f"{lib_y} is now shared" in text
    parts.append(("terminal y", ok, f"exit {code}, {sharing_of(lib_y)}"))

    # At a terminal, a ZIP outside every library folder, in a folder with other files: n does not share it.
    dn = zip_in("downloads", "Answer No", 3)
    q = f"Share {dn.parent} as a new library folder, with the 3 other files and folders in it? [y/N] "
    code, text = on_terminal([ARGS.szn, "--data-dir", n.dir, "import", dn, "--yes"], [(q, "n\n")])
    shown["terminal, ZIP outside every library folder, n"] = text
    ok = code == 0 and signed(text) and sharing_of(dn.parent) == "not a library folder"
    parts.append(("terminal n", ok, f"exit {code}, {sharing_of(dn.parent)}"))

    # At a terminal, from the review prompt: [s], then Enter (no by default).
    lib_e = library_folder("lib-enter", False)
    ce = rip("lib-enter", "Answer Enter")
    q = f"Share the library folder {lib_e}? [y/N] "
    code, text = on_terminal([ARGS.szn, "--data-dir", n.dir, "import", ce], [("discard > ", "s\n"), (q, "\n")])
    shown["terminal, review prompt, Enter"] = text
    line = f"The library folder {lib_e} is not shared: others cannot download this release."
    ok = code == 0 and signed(text) and sharing_of(lib_e) == "not shared" and line in text
    parts.append(("terminal Enter", ok, f"exit {code}, {sharing_of(lib_e)}, review line shown {line in text}"))

    # At a terminal with --no-share: no question.
    f = rip("outside", "No Share Flag")
    code, text = on_terminal([ARGS.szn, "--data-dir", n.dir, "import", f, "--yes", "--no-share"], [])
    ok = code == 0 and signed(text) and "[y/N]" not in text and "\nwarning: " not in text
    ok = ok and sharing_of(f) == "not a library folder"
    parts.append(("--no-share", ok, f"exit {code}, {sharing_of(f)}"))

    for k, v in shown.items():
        log(f"check 17 output, {k}:\n{v}")
    n.stop()
    result(17, all(p[1] for p in parts), "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts))

# ---------------------------------------------------------------------------------------------------------------
# Identities (Phase B2)


def masked(text, words):
    """Text with recovery words replaced by dots, for the log."""
    for w in set(words.split()):
        text = re.sub(rf"\b{re.escape(w)}\b", "·" * len(w), text)
    return text


def entry_of(node, entry):
    """`szn entry` (with its status), or None when the node does not hold it."""
    p = node.szn_raw("entry", entry, timeout=120)
    return json.loads(p.stdout.decode()) if p.returncode == 0 else None


def status_of(node, entry):
    return (entry_of(node, entry) or {}).get("status")


def identity_state(node, key):
    return next((x["state"] for x in node.szn("identity", "list")["identities"] if x["key"] == key), None)


def fixture_copy(name, preset):
    """A copy of a synthetic rip (szn-fixtures) of its own, to import once."""
    gen = ARGS.scratch / "run" / "id-fixtures"
    if not (gen / preset).exists():
        run([ARGS.bin / "szn-fixtures", gen, preset])
    d = ARGS.scratch / "run" / "id-imports" / name
    shutil.copytree(gen / preset, d)
    return d


def import_as(node, path, who=None):
    """Imports a release and signs it (as `who`, else the main identity) without sharing its folder."""
    review = node.szn("import", path)
    need(not review.get("blocked"), f"{node.name}: the import of {path} is blocked")
    return node.szn("import", "--sign", str(review["id"]), "--no-share", *(["--as", who] if who else []))


def check_13(c, i):
    """Recovery words: the 24 words szn init shows restore the same root key file on another computer (typed at a
    terminal over two lines); szn identity words shows them again, also from an encrypted root key file; a group made
    with szn identity new is restored from its words read from standard input (identity join --recover); a wrong
    word is refused."""
    parts, shown = [], {}
    w1, w2, w3, w4 = Node("w1"), Node("w2"), Node("w3"), Node("w4")
    for n in (w1, w2, w3, w4):
        n.dir.mkdir(parents=True, exist_ok=True)
        n.dl.mkdir(parents=True, exist_ok=True)
    v = w1.init()
    words = v["words"]
    again = w1.szn("identity", "words", w1.root_key)["words"]
    parts.append(("szn init shows 24 words, szn identity words the same", len(words.split()) == 24 and again == words,
                  ""))

    # At a terminal on another computer: 12 words, then the other 12.
    ws = words.split()
    code, text = on_terminal([ARGS.szn, "--data-dir", w2.dir, "init", "--recover", "--root-key-out", w2.root_key],
                             [("Recovery words: ", " ".join(ws[:12]) + "\n"), ("More words: ", " ".join(ws[12:]) + "\n")])
    shown["szn init --recover at a terminal"] = masked(text, words)
    same_key = f"Identity {v['identity']}" in text
    same_file = w2.root_key.exists() and w2.root_key.read_bytes() == w1.root_key.read_bytes()
    parts.append(("init --recover", code == 0 and same_key and same_file,
                  f"exit {code}, same identity {same_key}, byte-identical root key file {same_file}"))

    # An encrypted root key file.
    pw = {"SZN_PASSPHRASE": "made-up passphrase 7"}
    v3 = w3.szn("init", "--passphrase", "--root-key-out", w3.root_key, env=pw)
    enc = w3.root_key.read_bytes().startswith(b"age-encryption.org/v1")
    w3words = w3.szn("identity", "words", w3.root_key, env=pw)["words"]
    wrong_pw = w3.szn_raw("identity", "words", w3.root_key, env={"SZN_PASSPHRASE": "not it"}).returncode != 0
    parts.append(("encrypted", enc and w3words == v3["words"] and wrong_pw,
                  f"age-encrypted {enc}, same words {w3words == v3['words']}, wrong passphrase refused {wrong_pw}"))

    # A group's root key, restored on another node from standard input.
    for n in (w1, w2):
        n.config()
    start_all([w1, w2])
    g = w1.szn("identity", "new", "--root-key-out", w1.dir / "group.key")
    gwords = w1.szn("identity", "words", w1.dir / "group.key")["words"]
    j = w2.szn("identity", "join", "--recover", "--root-key-out", w2.dir / "group.key", stdin=gwords + "\n")
    same_group = (j["key"] == g["key"] and gwords == g["words"] and j["state"] == "active"
                  and (w2.dir / "group.key").read_bytes() == (w1.dir / "group.key").read_bytes())
    listed = [x["key"] for x in w2.szn("identity", "list")["identities"]]
    parts.append(("group", same_group and listed == [w2.key, g["key"]],
                  f"same key, words and file, {j['state']}; w2 holds {len(listed)} identities"))
    w1.stop()
    w2.stop()

    # A wrong word: refused, and no node made.
    bad = ws[:23] + [next(x for x in ("abandon", "zoo") if x != ws[23])]
    p = w4.szn_raw("init", "--recover", "--root-key-out", w4.root_key, json_out=False, stdin=" ".join(bad) + "\n")
    err = p.stderr.decode(errors="replace").strip()
    shown["a wrong last word"] = err
    p2 = w4.szn_raw("init", "--recover", "--root-key-out", w4.root_key, json_out=False, stdin=" ".join(ws[:20]))
    shown["20 words"] = p2.stderr.decode(errors="replace").strip()
    refused = (p.returncode != 0 and p2.returncode != 0 and not w4.root_key.exists()
               and not (w4.dir / "identities").exists())
    parts.append(("wrong words", refused, f"exit {p.returncode} and {p2.returncode}"))

    for k, t in shown.items():
        log(f"check 13 output, {k}:\n{t}")
    result(13, all(x[1] for x in parts),
           "; ".join(f"{x[0]}: {'ok' if x[1] else 'FAILED'}" + (f" ({x[2]})" if x[2] else "") for x in parts))


def id_nodes(c):
    """The nodes of checks 14 to 16: `fd` (a founder: their own identity, and a group made with szn identity new),
    `ad` (an admin who joins the group without its root key) and `fl` (follows the founder and the group)."""
    if getattr(c, "fd", None):
        return
    if not getattr(ARGS, "boot_addr", None):
        boot = Node("idboot")
        boot.init()
        boot.config()
        boot.start()
        ARGS.boot_addr = boot.p2p_addr()
    fd, ad, fl = Node("fd"), Node("ad"), Node("fl")
    for n in (fd, ad, fl):
        n.init()
        n.config()
    start_all([fd, ad, fl])
    g = fd.szn("identity", "new", "--root-key-out", fd.dir / "group.key", "--label", "founder desk")
    c.group, c.group_fp, c.group_root = g["key"], g["fp"], fd.dir / "group.key"
    fd.szn("profile", "set", "--name", "Wren Calloway")
    fd.szn("profile", "set", "--as", c.group_fp[:6], "--name", "Lantern Row")
    c.group_link = fd.szn("link", "--as", "lantern row")["link"]
    fl.szn("follow", fd.key)
    fl.szn("follow", c.group_link)
    c.fd, c.ad, c.fl = fd, ad, fl


def check_14(c, i):
    """One node, two identities: the founder publishes a release as themself and one as the group (--as with the
    group's profile name); a follower of both sees both, each under its own author. The founder's node counts the
    group as followed: on szn show, a made-up release only the group signed has its record followed and 1 trusted
    author, and the version both signed has 2."""
    id_nodes(c)
    fd, fl = c.fd, c.fl
    ids = fd.szn("identity", "list")["identities"]
    a = import_as(fd, fixture_copy("founder", "tracks-flac8-eac"))
    b = import_as(fd, fixture_copy("group", "tracks-flac5-xld"), "Lantern Row")
    c.group_version = b["version"]

    def seen():
        ea, eb = entry_of(fl, a["entry"]), entry_of(fl, b["entry"])
        return ea and eb and ea["status"] == "valid" and eb["status"] == "valid" and (ea, eb)

    ea, eb = wait_for("fl to see both records", seen, 300, every=3, on_retry=fl.sync)
    order = [(x["key"], x["main"], x["state"]) for x in ids] == [(fd.key, True, "active"), (c.group, False, "active")]
    authors = ea["author"]["key"] == fd.key and eb["author"]["key"] == c.group
    signers = ea["signer"] != eb["signer"]
    st = fd.szn("status")

    def trusted_authors(page, version):
        return next((v["trusted_authors"] for v in page["versions"] if v["version"] == version), None)

    only = ARGS.scratch / "run" / "id-imports" / "group only"
    synth_release(only, "Lantern Row", "Tin Roof Signals", 1, seed=140)
    g = import_as(fd, only, "Lantern Row")
    page = fd.szn("show", g["version"])
    log(f"check 14 output, szn show on the founder's node of a release only the group signed:\n"
        f"{fd.szn('show', g['version'], json_out=False)}")
    own_class = page["records"][g["entry"]]["author"].get("class")
    own_authors = trusted_authors(page, g["version"])
    both = trusted_authors(fd.szn("show", b["version"]), b["version"])
    own_view = own_class == "followed" and own_authors == 1 and both == 2
    result(14, order and authors and signers and st.get("identities") == 2 and own_view,
           f"fd holds {len(ids)} identities (main first, both active: {order}); fl sees the founder's record and the "
           f"group's, both {ea['author'].get('class')}/{eb['author'].get('class')} (right authors: {authors}, one "
           f"device key each: {signers}); on fd, a release only the group signed: {own_class}, {own_authors} trusted "
           f"author; the version both signed: {both} trusted authors")


def check_15(c, i):
    """Joining the group without its root key: the admin's node prints a device key and its fingerprint and refuses to
    sign as the group; the founder's szn device add shows the same fingerprint and asks (y); at its next sync the
    admin's node signs a release as the group, and a follower of the group sees it."""
    id_nodes(c)
    fd, ad, fl = c.fd, c.ad, c.fl
    shown = {}
    code, text = on_terminal([ARGS.szn, "--data-dir", ad.dir, "identity", "join", c.group_link, "--label", "admin desk"],
                             [])
    shown["identity join on the admin's node"] = text
    dev = re.search(r"Device key\s+(szd1\w+)", text)
    fp = re.search(r"Fingerprint\s+(\w{4} \w{4} \w{4} \w{4})", text)
    need(code == 0 and dev and fp, f"identity join: exit {code}: {text[-400:]}")
    dev, fp = dev.group(1), fp.group(1)
    waiting = identity_state(ad, c.group)
    p = ad.szn_raw("note", c.group_version, "preferred", "--text", "too early", "--as", c.group_fp[:6],
                   json_out=False)
    early = p.stderr.decode(errors="replace").strip()
    shown["signing as the group before device add"] = early
    refused = p.returncode != 0 and "waiting for the founder" in early

    code2, text2 = on_terminal([ARGS.szn, "--data-dir", fd.dir, "device", "add", dev, "--root-key", c.group_root,
                                "--label", "admin desk"], [("[y/N] ", "y\n")])
    shown["device add on the founder's node, at a terminal"] = text2
    same_fp = fp in text2
    wait_for("ad to sign as the group", lambda: identity_state(ad, c.group) == "active", 300, every=3,
             on_retry=ad.sync)
    r = import_as(ad, fixture_copy("admin", "image-flac0-eac"), c.group_fp[:6])
    c.admin_device, c.admin_record = dev, r["entry"]

    def seen():
        e = entry_of(fl, r["entry"])
        return e if e and e["status"] == "valid" else None

    e = wait_for("fl to see the admin's record", seen, 300, every=3, on_retry=fl.sync)
    for k, t in shown.items():
        log(f"check 15 output, {k}:\n{t}")
    ok = (waiting == "waiting" and refused and code2 == 0 and same_fp and e["author"]["key"] == c.group
          and e["signer"] == dev)
    result(15, ok, f"before device add: {waiting}, signing refused {refused}; device add showed the join's "
           f"fingerprint {same_fp} (exit {code2}); fl sees the admin's record ({e['author'].get('class')}; author the "
           f"group: {e['author']['key'] == c.group}, signed by the admin's device: {e['signer'] == dev})")


def check_16(c, i):
    """Revoking the admin's device key: with the founder's node offline, the founder revokes it keeping what it signed
    so far; the admin signs one more note as the group, which the follower gets; once the founder's node is back,
    that note is revoked at the follower (and at the founder's node), what was kept stays valid, and the admin's node
    refuses to sign as the group."""
    fd, ad, fl = c.fd, c.ad, c.fl
    need(getattr(c, "admin_device", None), "check 15 did not add the admin's device")
    gas = c.group_fp[:6]
    kept = ad.szn("note", c.group_version, "preferred", "--text", "kept", "--as", gas)["entry"]
    wait_for("fd to hold the admin's note", lambda: status_of(fd, kept) == "valid", 300, every=3, on_retry=fd.sync)

    # The founder's node offline: no bootstrap peer, and none of the peer addresses it keeps (peer cache, provider
    # records), so it dials nobody and nobody knows its new port.
    fd.stop()
    db = sqlite3.connect(fd.dir / "net" / "net.sqlite")
    db.execute("DELETE FROM peer_cache")
    db.execute("DELETE FROM providers")
    db.commit()
    db.close()
    fd.config(bootstrap=[])
    fd.start()
    rv = fd.szn("device", "revoke", c.admin_device, "--root-key", c.group_root, "--keep-all")
    peers = fd.szn("peers")["peers"]
    later = ad.szn("note", c.group_version, "bad-rip", "--text", "after the revoke", "--as", gas)["entry"]
    wait_for("fl to get the admin's later note", lambda: status_of(fl, later) == "valid", 300, every=3,
             on_retry=fl.sync)
    peers += fd.szn("peers")["peers"]
    alone = peers == []
    if not alone:
        log(f"check 16: the founder's node was not offline: {json.dumps(peers)[:600]}")

    # Back online.
    fd.stop()
    fd.extra.pop("bootstrap")
    fd.config()
    fd.start()
    wait_for("fl to revoke the admin's later note", lambda: status_of(fl, later) == "revoked", 600, every=3,
             on_retry=fl.sync)
    wait_for("fd to revoke the admin's later note", lambda: status_of(fd, later) == "revoked", 600, every=3,
             on_retry=fd.sync)
    wait_for("ad to learn of the revoke", lambda: identity_state(ad, c.group) == "revoked", 600, every=3,
             on_retry=ad.sync)
    still = {e: status_of(fl, e) for e in (kept, c.admin_record)}
    p = ad.szn_raw("note", c.group_version, "preferred", "--text", "refused", "--as", gas, json_out=False)
    after = p.stderr.decode(errors="replace").strip()
    log(f"check 16 output, signing as the group after the revoke:\n{after}")
    refused = p.returncode != 0 and "was revoked" in after
    ok = alone and all(v == "valid" for v in still.values()) and refused
    result(16, ok, f"revoke {rv.get('id', '?')[:12]} made offline ({alone}); the note signed after it: revoked at "
           f"fl and fd; kept note and record at fl: {', '.join(still.values())}; the admin's node then refuses to "
           f"sign as the group: {refused}")



def qsize(n):
    """Bytes as `szn` shows quotas: decimal units, one decimal under 10."""
    units = ["B", "KB", "MB", "GB", "TB"]
    x, k = float(n), 0
    while x >= 1000 and k < len(units) - 1:
        x /= 1000
        k += 1
    if k == 0:
        return f"{n} B"
    t = f"{x:.1f}" if x < 10 else f"{x:.0f}"
    return f"{t.removesuffix('.0')} {units[k]}"


def check_29(c, i):
    """Feed quotas: a follower sets a small limit for an author (szn follow --limit, then szn limit <size>). Near it,
    szn sync, szn status and szn following say so with what is used and the limit. Once a release takes the author
    over it, the author's retract and the revoke of a stolen second device still arrive, a newer release does not,
    and later rounds store nothing; after szn limit double that release arrives without a restart, the one the stolen
    device signed never does, and szn limit default puts back the default. Self-contained: its own nodes and made-up
    releases, so `--checks 29` runs alone."""
    base = ARGS.scratch / "run" / "c29"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    if not getattr(ARGS, "boot_addr", None):
        boot = Node("qboot")
        boot.init()
        boot.config()
        boot.start()
        ARGS.boot_addr = boot.p2p_addr()
    qa, qs, qf = Node("qa"), Node("qs"), Node("qf")
    qa.init()
    qs.init(root_key=qa.root_key, label="laptop")
    qf.init()
    for n in (qa, qs, qf):
        n.config()
    start_all([qa, qs, qf])
    name = "Marrow Lane"
    parts, shown = [], {}

    # The author: a profile with a 236 KB avatar, and three releases with a cover each (a thumbnail of 50 to 100 KB).
    avatar = base / "avatar.png"
    avatar.write_bytes(png_bytes(280, 280, 2900))
    qa.szn("profile", "set", "--name", name, "--avatar", avatar)

    def publish(node, title, seed):
        d = base / "rips" / title
        synth_release(d, name, title, 1, seed=seed, seconds=1)
        (d / "cover.png").write_bytes(png_bytes(256, 256, seed))
        return import_as(node, d)["entry"]

    rel = [publish(qa, f"Quiet Hours {k}", 2900 + k) for k in (1, 2, 3)]

    def held(e):
        return status_of(qf, e) == "valid"

    def use():
        return qf.szn("limit", qa.key)["quota"]

    def said(q):
        return f"{qsize(q['used'])} of {qsize(q['of'])}"

    def shows(level, q):
        """What szn sync, szn status and szn following say of the author, and whether it is the warning expected."""
        line = f"{level.capitalize()} quota: {name}: {said(q)}"
        mark = f"[[{level.upper()} QUOTA]] {said(q)}"
        outs = {cmd: qf.szn(cmd, json_out=False) for cmd in ("sync", "status", "following")}
        for cmd, text in outs.items():
            shown[f"szn {cmd}, {level}"] = "\n".join(x for x in text.splitlines() if "quota" in x.lower()
                                                     or name in x)
        ok = (line in outs["sync"].splitlines() and line in outs["status"].splitlines()
              and any(x.startswith("  1. ") and x.endswith(mark) for x in outs["following"].splitlines()))
        return ok, line

    # Followed with a 2 MB limit: everything arrives.
    qf.szn("follow", qa.key, "--limit", "2M")
    wait_for("qf to hold the author's releases", lambda: all(held(e) for e in rel), 300, every=3, on_retry=qf.sync)
    q = use()
    ok = q["limit"] == 2_000_000 and q["custom"] and q["level"] == "ok"
    parts.append(("follow --limit 2M", ok, f"limit {q['limit']}, {q['level']}, {q['entries']} entries, "
                  f"{q['blob_bytes']} bytes of small blobs"))

    # A limit the author's small blobs fill to 80 to 95 %: near. Its per-day limit (a 50,000th of it) stays above the
    # entries held, which all date from today, and one more release (a thumbnail) takes the author over it.
    blob, entries, day = q["blob_bytes"], q["entries"], q["busiest_day"]
    per_release = (blob - avatar.stat().st_size) // len(rel)
    lim = max(50_000 * (day + 2) + 1, -(-blob * 20 // 19))
    need(blob * 5 >= lim * 4 and lim < blob + per_release * 4 // 5,
         f"no limit fits {blob} bytes of small blobs ({per_release} a release) in {entries} entries")
    shown["szn limit <size>"] = qf.szn("limit", qa.key, str(lim), json_out=False).strip()
    q = use()
    ok, line = shows("near", q)
    ok = ok and q["level"] == "near" and q["measure"] == "blob_bytes" and q["limit"] == lim
    parts.append(("near", ok, f"limit {lim}: {line!r}"))

    # A fourth release takes the author over the limit.
    r4 = publish(qa, "Quiet Hours 4", 2904)
    wait_for("qf to hold the fourth release", lambda: held(r4), 300, every=3, on_retry=qf.sync)
    q = use()
    ok, line = shows("over", q)
    ok = ok and q["level"] == "over" and q["measure"] == "blob_bytes"
    parts.append(("over", ok, repr(line)))

    # Over the limit: a fifth release, a retract of the first, and a second device of the author (a laptop) that is
    # stolen: it signs a release, and the author revokes it with the root key, keeping nothing.
    r5 = publish(qa, "Quiet Hours 5", 2905)
    rt = qa.szn("retract", rel[0])["entry"]
    rs = publish(qs, "Borrowed Keys", 2909)
    rv = qa.szn("device", "revoke", qs.device, "--root-key", qa.root_key)["id"]

    def control_in():
        return held(rt) and entry_of(qf, rv) is not None

    wait_for("qf to get the retract and the revoke", control_in, 300, every=3, on_retry=qf.sync)
    rounds = [qf.szn("sync") for _ in range(3)]
    stored = [r["stored"] for r in rounds]
    retracted = record_of(qf, rel[0])[0]["retracted"]
    r5_none, rs_none = entry_of(qf, r5) is None, entry_of(qf, rs) is None
    ok = retracted and r5_none and rs_none and stored == [0, 0, 0]
    parts.append(("control entries over the limit", ok,
                  f"retract and revoke held, first release retracted {retracted}; fifth release not held {r5_none}, "
                  f"the stolen device's release not held {rs_none}; stored in the next rounds {stored}"))

    # Doubled: the fifth release arrives without a restart; the stolen device's release never does.
    shown["szn limit double"] = qf.szn("limit", qa.key, "double", json_out=False).strip()
    q = use()
    doubled = q["limit"] == 2 * lim and q["level"] == "ok"
    wait_for("qf to get the fifth release", lambda: held(r5), 300, every=3, on_retry=qf.sync)
    for _ in range(2):
        qf.sync()
    rs_status = status_of(qf, rs)
    after = qf.szn("sync", json_out=False)
    quiet = "quota" not in after.lower()
    ok = doubled and rs_status in (None, "revoked") and quiet
    parts.append(("double", ok, f"limit {q['limit']} ({q['level']}); fifth release held; the stolen device's "
                  f"release: {rs_status or 'not held'}; no warning in szn sync {quiet}"))

    # Back to the default (1 GB).
    shown["szn limit default"] = qf.szn("limit", qa.key, "default", json_out=False).strip()
    shown["szn limit"] = qf.szn("limit", qa.key, json_out=False).strip()
    q = use()
    ok = not q["custom"] and q["limit"] == 1_000_000_000 and q["level"] == "ok" and "(default)" in shown["szn limit"]
    parts.append(("default", ok, f"limit {q['limit']}, custom {q['custom']}"))

    for n in (qa, qs, qf):
        n.stop()
    for k, t in shown.items():
        log(f"check 29 output, {k}:\n{t}")
    result(29, all(x[1] for x in parts),
           "; ".join(f"{x[0]}: {'ok' if x[1] else 'FAILED'}" + (f" ({x[2]})" if x[2] else "") for x in parts))


def check_30(c, i):
    """Backups: a user follows four keys in an order (one with a limit), signs a release in a library folder, founds
    a group with an invite out, joins another group, shares a second folder with their own group, and turns the
    automatic copy on; szn backup save writes a backup. With every other node offline, the data folder wiped, szn
    init --recover --backup brings it all back (the release valid from the backup alone); again with --revoke-old,
    after which the old device key is revoked and the release stays valid on the other founder's node; szn backup
    restore into a running node of the same identity appends follows, leaves its own limit and adds the groups; a
    cut file and another identity's root key are refused, nothing changed. Self-contained, so `--checks 30` runs
    alone."""
    base = ARGS.scratch / "run" / "c30"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    boot = None
    if not getattr(ARGS, "boot_addr", None):
        boot = Node("bboot")
        boot.init()
        boot.config()
        boot.start()
        ARGS.boot_addr = boot.p2p_addr()
    ba, bg = Node("ba"), Node("bg")
    ba.init()
    bg.init()
    keys = []
    for k in range(3):
        n = Node(f"bk{k}")
        keys.append(n.init()["identity"])
    ba.config(upload_slots=3)
    bg.config()
    start_all([ba, bg])
    parts, shown = [], {}
    words = ba.szn("identity", "words", ba.root_key)["words"]

    # The user's node.
    ba.szn("profile", "set", "--name", "Odile Varenne")
    follows = [keys[1], bg.key, keys[0], keys[2]]
    for k in follows:
        ba.szn("follow", k)
    ba.szn("limit", keys[0], "5M")
    music = base / "music"
    rel_dir = music / "Odile Varenne - Salt Meadow"
    synth_release(rel_dir, "Odile Varenne", "Salt Meadow", 2, seed=3001, seconds=1)
    ba.szn("library", "add", music, "--share")
    rel = import_as(ba, rel_dir)["entry"]
    own = ba.szn("group", "create", "Night Shift")
    invite = ba.szn("group", "invite", own["id"], "--name", "Ines")
    other = bg.szn("group", "create", "Pantry")
    link = bg.szn("group", "invite", other["id"], "--name", "Odile")["link"]
    ba.szn("group", "join", link)

    def joined():
        g = next((x for x in ba.szn("group", "list")["groups"] if x["id"] == other["id"]), None)
        return g and g["state"] == "joined"

    wait_for("ba to join the other group", joined, 300, every=3, on_retry=ba.sync)
    shared = base / "shared"
    synth_release(shared / "Night Shift - Low Tide", "Night Shift", "Low Tide", 1, seed=3002, seconds=1)
    ba.szn("library", "add", shared, "--group", own["id"])
    bg.szn("follow", ba.key)
    wait_for("bg to hold ba's release", lambda: status_of(bg, rel) == "valid", 300, every=3, on_retry=bg.sync)

    copies = base / "copies"
    copies.mkdir()
    extra = dict(ba.extra, backup_auto=True, backup_dir=str(copies), backup_keep=2)
    ba.stop()
    ba.config(**extra)
    ba.start()
    auto = wait_for("an automatic copy", lambda: (ba.szn("backup", "status").get("last") or None), 120, every=2)
    mode = oct(Path(auto["path"]).stat().st_mode & 0o777)
    parts.append(("automatic copy", Path(auto["path"]).parent == copies and mode == "0o600",
                  f"{Path(auto['path']).name}, {auto['size']} bytes, mode {mode}"))
    file = base / "odile.szbackup"
    t = time.time()
    saved = ba.szn("backup", "save", file)
    took = time.time() - t
    head = file.read_bytes()[:200]
    parts.append(("szn backup save", saved["size"] == file.stat().st_size and head.startswith(b"sazanami backup v1\n")
                  and oct(file.stat().st_mode & 0o777) == "0o600", f"{saved['size']} bytes in {took:.1f} s"))
    shown["szn backup status"] = ba.szn("backup", "status", json_out=False)
    old_device = ba.device
    before = {
        "following": [x["key"] for x in ba.szn("following")["following"]],
        "library": sorted((x["path"], x["shared"], tuple(x["groups"])) for x in ba.szn("library", "list")["folders"]),
    }

    # Everything offline; the node gone.
    for n in [ba, bg] + ([boot] if boot else []):
        n.stop()
    root_copy = base / "root.key"
    shutil.copy(ba.root_key, root_copy)

    def wipe(n):
        shutil.rmtree(n.dir)
        n.dir.mkdir(parents=True)

    def restored_ok(label, revoke):
        """Restores ba from its words and the backup, offline, and checks what came back."""
        wipe(ba)
        args = ["init", "--recover", "--root-key-out", ba.root_key, "--backup", file] + (["--revoke-old"] if revoke
                                                                                         else [])
        t = time.time()
        p = ba.szn_raw(*args, json_out=revoke, stdin=words + "\n")
        took = time.time() - t
        text = masked(p.stdout.decode(errors="replace") + p.stderr.decode(errors="replace"), words)
        need(p.returncode == 0, f"init --backup: exit {p.returncode}: {text[-600:]}")
        if revoke:
            out = json.loads(p.stdout.decode())
            revoked = out["restored"].get("revoked") or []
            c.backup_revoke = revoked[0]["entry"] if revoked else None
            text = json.dumps(revoked, indent=1)
        shown[f"szn init --recover --backup{' --revoke-old' if revoke else ''}"] = text
        conf = (ba.dir / "config.toml").read_text()
        settings = "upload_slots = 3" in conf and "backup_auto = true" in conf
        ba.config(**extra)
        ba.start()
        st = ba.szn("status")
        follow_order = [x["key"] for x in ba.szn("following")["following"]] == follows
        limit = ba.szn("limit", keys[0])["quota"]
        groups = {g["name"]: g for g in ba.szn("group", "list")["groups"]}
        mine = ba.szn("group", "show", own["id"]) if "Night Shift" in groups else {}
        inv = [x for x in mine.get("invites", []) if x["id"] == invite["id"]]
        lib = sorted((x["path"], x["shared"], tuple(x["groups"])) for x in ba.szn("library", "list")["folders"])
        rel_ok = status_of(ba, rel) == "valid"
        prof = ba.szn("profile")
        prof = prof.get("name") or (prof.get("profile") or {}).get("name")
        devs = ba.szn("device", "list")["devices"]
        old = next((d for d in devs if d["key"] == old_device), {})
        checks = {
            "same identity": st["identity"] == ba.key,
            "follows in order": follow_order,
            "limit": limit["limit"] == 5_000_000 and limit["custom"],
            "groups": set(groups) == {"Night Shift", "Pantry"} and groups["Night Shift"]["role"] == "founder",
            "invite": len(inv) == 1 and inv[0]["state"] == "open",
            "folders": lib == before["library"],
            "release": rel_ok,
            "settings": settings,
            "old device": old.get("revoked") is revoke,
            "profile": prof == "Odile Varenne",
        }
        parts.append((label, all(checks.values()),
                      ", ".join(f"{k} {'ok' if v else 'NO'}" for k, v in checks.items()) + f"; init took {took:.1f} s"))
        ba.stop()

    restored_ok("init --backup", False)
    restored_ok("init --backup --revoke-old", True)

    # The other founder's node sees the revocation and keeps the release valid.
    start_all([bg] + ([boot] if boot else []))
    ba.start()

    def revoked_there():
        return c.backup_revoke and status_of(bg, c.backup_revoke) == "valid" or None

    seen = wait_for("bg to get the revocation", revoked_there, 300, every=3, on_retry=bg.sync)
    parts.append(("revoked elsewhere", bool(seen) and status_of(bg, rel) == "valid",
                  f"the revocation on bg: {status_of(bg, c.backup_revoke)}; the release: {status_of(bg, rel)}"))
    ba.stop()

    # Into a running node of the same identity, with its own follow and limit.
    bn = Node("bn")
    bn.init(root_key=root_copy)
    bn.config()
    bn.start()
    bn.szn("follow", keys[2])
    bn.szn("limit", keys[2], "7M")
    bn.szn("follow", keys[0], "--limit", "9M")
    cut = base / "cut.szbackup"
    cut.write_bytes(file.read_bytes()[: file.stat().st_size // 2])
    p1 = bn.szn_raw("backup", "restore", cut, "--root-key", root_copy, json_out=False)
    p2 = bn.szn_raw("backup", "restore", file, "--root-key", Node("bk0").root_key, json_out=False)
    shown["a cut file"] = p1.stderr.decode(errors="replace").strip()
    shown["another identity's root key"] = p2.stderr.decode(errors="replace").strip()
    unchanged = [x["key"] for x in bn.szn("following")["following"]] == [keys[2], keys[0]]
    parts.append(("refused", p1.returncode != 0 and p2.returncode != 0 and unchanged
                  and "is for the identity" in shown["another identity's root key"],
                  f"exit {p1.returncode} and {p2.returncode}, nothing changed {unchanged}"))
    t = time.time()
    r = bn.szn("backup", "restore", file, "--root-key", root_copy)
    took = time.time() - t
    shown["szn backup restore"] = bn.szn("backup", "restore", file, "--root-key", root_copy, json_out=False)
    order = [x["key"] for x in bn.szn("following")["following"]]
    want = [keys[2], keys[0]] + [k for k in follows if k not in (keys[2], keys[0])]
    lim0 = bn.szn("limit", keys[0])["quota"]["limit"]
    groups = sorted(g["name"] for g in bn.szn("group", "list")["groups"])
    conf = (bn.dir / "config.toml").read_text()
    lib = bn.szn("library", "list")["folders"]
    ok = (order == want and lim0 == 9_000_000 and groups == ["Night Shift", "Pantry"] and "upload_slots" not in conf
          and not any(x["path"] in (str(music), str(shared)) for x in lib) and r["follows"]["added"] == 2)
    parts.append(("restore into a running node", ok, f"follows {len(order)} (appended {r['follows']['added']}), "
                  f"own limit kept {lim0 == 9_000_000}, groups {groups}, settings and folders left; {took:.1f} s"))
    bn.stop()
    for n in [bg] + ([boot] if boot else []):
        n.stop()
    for k, t in shown.items():
        log(f"check 30 output, {k}:\n{t}")
    result(30, all(x[1] for x in parts),
           "; ".join(f"{x[0]}: {'ok' if x[1] else 'FAILED'}" + (f" ({x[2]})" if x[2] else "") for x in parts))


def main():
    global ARGS
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", type=Path, default=Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "release",
                    help="folder with the szn and szn-fixtures binaries")
    ap.add_argument("--samples", type=Path, default=Path("/workspace/sazanami/samples"))
    ap.add_argument("--data", type=Path, default=Path.home() / ".cache/sazanami/e2e", help="node data folders")
    ap.add_argument("--scratch", type=Path, default=Path("/workspace/sazanami/scratch/e2e"),
                    help="prepared inputs and downloads")
    ap.add_argument("--checks", type=lambda s: {int(x) for x in s.split(",")}, default=None)
    ap.add_argument("--keep", action="store_true", help="keep node data and downloads")
    ap.add_argument("--fresh", action="store_true", help="prepare the inputs again")
    ARGS = ap.parse_args()
    ARGS.szn = ARGS.bin / "szn"
    need(ARGS.szn.exists(), f"{ARGS.szn} not found; build with cargo build --release -p szn-cli -p szn-fixtures")
    for p in (ARGS.data, ARGS.scratch / "run"):
        if p.exists():
            shutil.rmtree(p)
    ARGS.data.mkdir(parents=True)
    (ARGS.scratch / "run").mkdir(parents=True)

    def on_signal(sig, _):
        log(f"signal {sig}: stopping the nodes")
        stop_all()
        sys.exit(130)

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    c = Ctx()
    crashed = None
    alone = ARGS.checks is not None and ARGS.checks <= ALONE
    try:
        i = None if alone else prepare_inputs()
        if not alone:
            phase_a(c, i)
        for n, f in [(11, check_11), (1, check_1), (2, check_2)]:
            if wanted(n):
                guarded(n, f, c, i)
        if not alone:
            phase_b(c, i)
        for n, f in [(3, check_3_4), (5, check_5), (6, check_6), (7, check_7), (8, check_8), (9, check_9),
                     (10, check_10), (12, check_12), (13, check_13), (14, check_14), (15, check_15), (16, check_16),
                     (17, check_17), (29, check_29), (30, check_30)]:
            # 4 needs 3; 16 needs 15, which needs the group's release of 14.
            if wanted(n) or (n == 3 and wanted(4)) or (n in (14, 15) and wanted(16)) or (n == 14 and wanted(15)):
                guarded(n, f, c, i)
    except Exception as e:
        crashed = e
        log(f"the run stopped: {e}")
        traceback.print_exc()
    finally:
        stop_all()
    print()
    print("Summary")
    for n in sorted({r[0] for r in RESULTS}):
        for check, ok, text in RESULTS:
            if check == n:
                print(f"  check {check:2}: {'PASS' if ok else 'FAIL'}  {text}")
    failed = [r for r in RESULTS if not r[1]]
    print(f"{len(RESULTS) - len(failed)}/{len(RESULTS)} checks passed in {time.time() - T0:.0f} s"
          + (f"; the run stopped early: {crashed}" if crashed else ""))
    if not failed and not crashed and not ARGS.keep:
        shutil.rmtree(ARGS.data, ignore_errors=True)
        shutil.rmtree(ARGS.scratch / "run", ignore_errors=True)
    else:
        print(f"Node data kept in {ARGS.data} (daemon.log in each), downloads in {ARGS.scratch / 'run'}")
    return 1 if failed or crashed else 0


def guarded(n, f, c, i):
    t = time.time()
    try:
        f(c, i)
    except Exception as e:
        traceback.print_exc()
        result(n, False, f"stopped with an error: {e}")
    log(f"check {n} took {time.time() - t:.0f} s")


if __name__ == "__main__":
    sys.exit(main())
