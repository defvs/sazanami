#!/usr/bin/env python3
"""manynodes: many Sazanami nodes at once, each in its own Docker container, on one isolated network.

Python 3 standard library only. Every node runs the `szn` binary of a release build (bind-mounted, so a rebuild is
picked up at the next container start) in a container made from the Arch Linux base image (the VM's glibc), on a
Docker network made with `--internal` and without an address of the host on its bridge: the nodes reach each other
and nothing else (no internet, no LAN, not the host). Every node's `bootstrap` names test nodes only; mDNS and UPnP
are off. `check-isolation` checks it from the nodes' logs and sockets.

    python3 -I tools/manynodes/mn.py prep                 # synthetic libraries (+ copies of two samples)
    python3 -I tools/manynodes/mn.py up                   # network, containers, identities, imports, follows
    python3 -I tools/manynodes/mn.py check-isolation
    python3 -I tools/manynodes/mn.py scenario NAME [...]  # bringup, sync, dht, dhtsparse, dl, diskfull, groups,
                                                          # backup, restarts, churn (--runs N, --minutes M)
    python3 -I tools/manynodes/mn.py status | szn NODE [--json] ARGS...
    python3 -I tools/manynodes/mn.py down [--images] [--wipe]  # remove containers, network, tmpfs mounts
                                                               # (and the image, and node data and downloads)

Paths (environment): MN_DATA (node data dirs, local disk: SQLite), MN_SCRATCH (libraries, downloads, results),
MN_BIN (the `szn` binary the nodes run; default MN_DATA/bin/szn, a copy of the release build made by hand, so that a
rebuild does not change the nodes under a run); MN_ONLY=e2 runs only the one-disk part of `diskfull`. Each node's
data dir is mounted at /data, its library at /music, its download folder at /dl. The daemon's log is
/data/daemon.log (kept on the host). The `diskfull` scenario mounts small tmpfs with `sudo -n mount`.
Results of each scenario go to MN_SCRATCH/results/<scenario>-<time>.json and the run log to MN_SCRATCH/mn.log.
"""

import argparse
import concurrent.futures as cf
import ipaddress
import json
import os
import random
import re
import shutil
import subprocess
import sys
import threading
import time
import zipfile
from pathlib import Path

NET = "szn-hunt-net"
SUBNET = "10.231.0"
IMAGE = "szn-hunt-nodes:base"
BASE_IMAGE = "archlinux:base"
PREFIX = "szn-hn-"
LABEL = "sazanami-hunt-nodes"
PORT = 4001
# Dials and connections show in the logs (the isolation check reads them), the rest at info.
LOG_FILTER = "info,libp2p_swarm=debug"

DATA = Path(os.environ.get("MN_DATA", "/home/dev/.cache/sazanami/hunt-nodes"))
SCR = Path(os.environ.get("MN_SCRATCH", "/workspace/sazanami/scratch/hunt/nodes"))
# A copy of the release build, so that a rebuild does not change the nodes under a run.
BIN = Path(os.environ.get("MN_BIN", str(DATA / "bin" / "szn")))
SAMPLES = Path("/workspace/sazanami/samples")
UID = os.getuid()
T0 = time.time()
LOCK = threading.Lock()


def log(msg):
    line = f"[{time.strftime('%H:%M:%S')} {time.time() - T0:7.1f}s] {msg}"
    with LOCK:
        print(line, flush=True)
        try:
            SCR.mkdir(parents=True, exist_ok=True)
            with open(SCR / "mn.log", "a") as f:
                f.write(line + "\n")
        except OSError:
            pass


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


def sh(cmd, timeout=600, check=True, input=None):
    p = subprocess.run([str(c) for c in cmd], capture_output=True, timeout=timeout, input=input)
    if check and p.returncode != 0:
        raise Fail(f"{' '.join(map(str, cmd))[:300]}: exit {p.returncode}: {p.stderr.decode(errors='replace')[-800:]}")
    return p


def wait_for(what, cond, timeout, every=2.0, on_retry=None, quiet=False):
    """Calls cond() until it returns something true. Returns (value, seconds) or raises Fail."""
    t = time.time()
    end = t + timeout
    last = None
    while True:
        try:
            v = cond()
            if v:
                return v, time.time() - t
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


def par(fn, items, workers=16):
    """fn over items in parallel; returns {item: result or Exception}."""
    out = {}
    with cf.ThreadPoolExecutor(max_workers=workers) as ex:
        futs = {ex.submit(fn, i): i for i in items}
        for f in cf.as_completed(futs):
            i = futs[f]
            try:
                out[i] = f.result()
            except Exception as e:  # noqa: BLE001 - every failure is reported
                out[i] = e
    return out


# ---------------------------------------------------------------------------------------------------------------
# Topology


def topology():
    """The nodes: name -> options. n01 and n02 are the bootstrap peers. Memory per container in MiB."""
    t = {}
    for i in range(1, 17):
        t[f"n{i:02d}"] = {"mem": 640}
    t["n01"]["boot"] = True
    t["n02"]["boot"] = True
    # Two nodes that must find out they are reachable (AutoNAT on the private network) instead of assuming it.
    t["n09"]["assume_reachable"] = False
    t["n10"]["assume_reachable"] = False
    # Nodes with samples decode more at import.
    for n in ("n11", "n12"):
        t[n]["mem"] = 900
    # n16: the downloader whose disk fills up: its download folder is a small tmpfs (made by `up`).
    t["n16"]["tmpfs_dl_mb"] = 1400
    return t


ALBUM_NODES = {  # node -> (artist, title, tracks, seconds, seed)
    "n03": ("Oriel Fenwick", "Paper Lanterns", 4, 30, 301),
    "n04": ("Brisa Mokoena", "Salt Road Hymns", 4, 30, 401),
    "n05": ("Tamsin Aldous", "Long Weather", 6, 60, 501),
    "n06": ("Ilse Varga", "Copper Wire", 3, 30, 601),
    "n07": ("Odo Prentiss", "Night Ferries", 3, 30, 701),
    "n08": ("Marit Solberg", "Glass Orchard", 3, 30, 801),
    "n09": ("Cass Whitlow", "Ember Lines", 3, 30, 901),
    "n10": ("Pell Arkwright", "Quiet Engines", 3, 30, 1001),
    "n15": ("Ysolde Brann", "Thin Ice Waltzes", 2, 20, 1501),
}

SAMPLE_COPIES = {
    "n11": ["digital/Maozon - Archived Anchor.zip", "cd/[2026.10.25] [451.degree] [RMRF-0002] Kugelblitz.zip"],
    "n12": ["digital/Maozon - Archived Anchor.zip"],
}


class Node:
    def __init__(self, name, opts):
        self.name = name
        self.opts = opts
        self.idx = int(name[1:])
        self.ip = f"{SUBNET}.{10 + self.idx}"
        self.cname = PREFIX + name
        self.dir = DATA / name
        self.music = SCR / "music" / name
        self.dl = SCR / "dl" / name
        self.state = {}
        sf = self.dir / "mn-state.json"
        if sf.exists():
            self.state = json.loads(sf.read_text())

    def save_state(self):
        (self.dir / "mn-state.json").write_text(json.dumps(self.state, indent=1))

    @property
    def key(self):
        return self.state.get("key")

    @property
    def peer_id(self):
        return self.state.get("peer_id")

    def addrs(self):
        return [f"/ip4/{self.ip}/tcp/{PORT}/p2p/{self.peer_id}",
                f"/ip4/{self.ip}/udp/{PORT}/quic-v1/p2p/{self.peer_id}"]

    # --- config ---
    def config(self, boot_addrs, **extra):
        c = {
            "api_listen": "127.0.0.1:0",
            "p2p_listen": [f"/ip4/0.0.0.0/tcp/{PORT}", f"/ip4/0.0.0.0/udp/{PORT}/quic-v1"],
            "bootstrap": boot_addrs,
            "mdns": False,
            "upnp": False,
            "relay_server": True,
            "assume_reachable": self.opts.get("assume_reachable", True),
            "accuraterip": False,
            "wifi_only": False,
            "download_dir": "/dl",
            "sync_interval_secs": 20,
            "announce_tick_secs": 5,
            "rescan_minutes": 0,
            "watch": False,
            "track_cache_bytes": 128 << 20,
            "outboard_cache_bytes": 32 << 20,
            "entry_cache_bytes": 16 << 20,
            "record_budget": 64 << 20,
            "write_tag_fixes": False,
        }
        c.update(self.state.get("config_extra", {}))
        c.update(extra)
        lines = [f"{k} = {json.dumps(v)}" for k, v in c.items() if v is not None]
        (self.dir / "config.toml").write_text("\n".join(lines) + "\n")

    def set_config(self, **extra):
        """Persistent config overrides (applied at the next start)."""
        ce = self.state.setdefault("config_extra", {})
        for k, v in extra.items():
            if v is None:
                ce.pop(k, None)
            else:
                ce[k] = v
        self.save_state()
        self.config(self.state["boot"])

    # --- container ---
    def mounts(self):
        m = [
            "-v", f"{self.dir}:/data",
            "-v", f"{self.music}:/music",
            "-v", f"{BIN}:/usr/local/bin/szn:ro",
        ]
        if self.opts.get("tmpfs_dl_mb"):
            m += ["-v", f"{self.tmpfs_path()}:/dl"]
        else:
            m += ["-v", f"{self.dl}:/dl"]
        for host, cont in self.opts.get("extra_mounts", []):
            m += ["-v", f"{host}:{cont}"]
        return m

    def tmpfs_path(self):
        return DATA / "tmpfs" / self.name

    def create(self):
        """docker create (not started)."""
        mem = f"{self.opts.get('mem', 640)}m"
        cmd = [
            "docker", "create", "--name", self.cname, "--hostname", self.name, "--label", LABEL,
            "--network", NET, "--ip", self.ip, "--memory", mem, "--memory-swap", mem,
            "--cap-add", "NET_ADMIN", "--user", f"{UID}:{UID}", "-e", f"HOME=/data/home",
            "-e", f"SZN_LOG={self.opts.get('log', LOG_FILTER)}", "--stop-timeout", "60",
            *self.mounts(), IMAGE,
            "sh", "-c", "exec szn --data-dir /data daemon >> /data/daemon.log 2>&1",
        ]
        sh(cmd)

    def cstate(self):
        p = sh(["docker", "inspect", "-f", "{{.State.Status}}", self.cname], check=False)
        return p.stdout.decode().strip() if p.returncode == 0 else "missing"

    def running(self):
        return self.cstate() == "running"

    def launch(self):
        api = self.dir / "api.json"
        if api.exists():
            api.unlink()
        sh(["docker", "start", self.cname])

    def wait_ready(self, timeout=180):
        def ready():
            s = self.cstate()
            if s not in ("running",):
                raise Fail(f"{self.name}: container {s} (see {self.dir}/daemon.log)")
            if not (self.dir / "api.json").exists():
                return False
            st = self.szn("status", timeout=30, check=False)
            if not isinstance(st, dict):
                return False
            net = st.get("net") or {}
            return st if net.get("running") and net.get("listen") else False

        st, took = wait_for(f"{self.name} to start", ready, timeout, every=1.0)
        if st["net"].get("peer_id") and self.state.get("peer_id") != st["net"]["peer_id"]:
            self.state["peer_id"] = st["net"]["peer_id"]
            self.save_state()
        return took

    def start(self, timeout=180):
        self.launch()
        return self.wait_ready(timeout)

    def stop(self, timeout=90):
        """Orderly stop (SIGTERM via docker stop: the daemon handles it)."""
        if self.cstate() == "paused":
            sh(["docker", "unpause", self.cname], check=False)
        t = time.time()
        sh(["docker", "stop", "-t", str(timeout), self.cname], timeout=timeout + 30, check=False)
        return time.time() - t

    def kill9(self):
        if self.cstate() == "paused":
            sh(["docker", "unpause", self.cname], check=False)
        sh(["docker", "kill", "-s", "KILL", self.cname], check=False)
        sh(["docker", "wait", self.cname], timeout=60, check=False)

    def pause(self):
        sh(["docker", "pause", self.cname])

    def unpause(self):
        sh(["docker", "unpause", self.cname])

    def net_exec(self, *args, check=True):
        """Runs `ip` or `tc` in the container's network namespace from the host (`sudo -n nsenter`), which also
        works while the container is paused (`docker exec` does not). Nothing to do for a stopped container: its
        namespace, routes and qdiscs went with it."""
        p = sh(["docker", "inspect", "-f", "{{.State.Pid}}", self.cname], check=False)
        pid = p.stdout.decode().strip() if p.returncode == 0 else "0"
        if pid in ("", "0"):
            return None
        return sh(["sudo", "-n", "nsenter", "-t", pid, "-n", *args], check=check)

    def exec(self, *args, root=False, timeout=120, check=True, stdin=None):
        cmd = ["docker", "exec"] + (["-i"] if stdin is not None else []) + (["--user", "0"] if root else []) + [
            self.cname] + list(args)
        return sh(cmd, timeout=timeout, check=check, input=stdin.encode() if isinstance(stdin, str) else stdin)

    def szn_raw(self, *args, json_out=True, timeout=600, stdin=None):
        cmd = ["szn", "--data-dir", "/data"] + (["--json"] if json_out else []) + [str(a) for a in args]
        return self.exec(*cmd, timeout=timeout, check=False, stdin=stdin)

    def szn(self, *args, json_out=True, timeout=600, check=True, stdin=None, ok_codes=(0,)):
        try:
            p = self.szn_raw(*args, json_out=json_out, timeout=timeout, stdin=stdin)
        except subprocess.TimeoutExpired as e:
            raise Fail(f"{self.name}: szn {' '.join(map(str, args))[:200]}: timed out after {timeout} s") from e
        if p.returncode not in ok_codes:
            if not check:
                return None
            raise Fail(
                f"{self.name}: szn {' '.join(map(str, args))[:200]}: exit {p.returncode}: "
                f"{p.stderr.decode(errors='replace').strip()[-600:]}"
            )
        if not json_out:
            return p.stdout.decode(errors="replace")
        out = p.stdout.decode(errors="replace")
        try:
            return json.loads(out) if out.strip() else None
        except json.JSONDecodeError:
            if check:
                raise Fail(f"{self.name}: szn {' '.join(map(str, args))[:200]}: not JSON: {out[:300]}")
            return None

    def sync(self, timeout=300):
        return self.szn("sync", timeout=timeout, check=False)

    def status(self):
        return self.szn("status", timeout=60)

    def proc_stats(self):
        """RSS (kB), threads and open fds of the daemon (PID 1 in its container)."""
        p = self.exec("sh", "-c", "grep -E '^(VmRSS|Threads):' /proc/1/status; ls /proc/1/fd | wc -l", check=False,
                      timeout=30)
        if p.returncode != 0:
            return None
        out = p.stdout.decode().split()  # VmRSS: N kB Threads: N FDS
        try:
            return {"rss_kb": int(out[1]), "threads": int(out[4]), "fds": int(out[5])}
        except (IndexError, ValueError):
            return None

    def log_text(self):
        f = self.dir / "daemon.log"
        return f.read_text(errors="replace") if f.exists() else ""


def nodes(names=None):
    t = topology()
    all_ = {n: Node(n, o) for n, o in t.items()}
    if names:
        return [all_[n] for n in names]
    return list(all_.values())


def N(name):
    return Node(name, topology()[name])


# ---------------------------------------------------------------------------------------------------------------
# Libraries


def synth_release(folder, artist, title, tracks, seed, seconds):
    """A made-up digital release: FLAC tracks of noise with tags (as tools/e2e)."""
    folder.mkdir(parents=True, exist_ok=True)
    rng = random.Random(seed)
    for n in range(1, tracks + 1):
        raw = rng.randbytes(44100 * 4 * seconds)
        out = folder / f"{n:02d} - Part {n}.flac"
        if out.exists():
            continue
        cmd = [
            "flac", "-s", "-f", "--force-raw-format", "--endian=little", "--sign=signed", "--channels=2",
            "--bps=16", "--sample-rate=44100", f"-TARTIST={artist}", f"-TALBUM={title}", f"-TALBUMARTIST={artist}",
            f"-TTITLE=Part {n}", f"-TTRACKNUMBER={n}", "-o", out, "-",
        ]
        subprocess.run([str(c) for c in cmd], input=raw, check=True, capture_output=True)


def album_dir(node):
    a = ALBUM_NODES[node]
    return SCR / "music" / node / f"{a[0]} - {a[1]}"


def cmd_prep(args):
    for n in nodes():
        for d in (n.music, n.dl, n.dir):
            d.mkdir(parents=True, exist_ok=True)
    for node, (artist, title, tracks, secs, seed) in ALBUM_NODES.items():
        synth_release(album_dir(node), artist, title, tracks, seed, secs)
        log(f"{node}: {artist} - {title} ({tracks} x {secs} s)")
    # n13: the same music as n03's album in other files: FLAC -0, renamed, retagged, one track as WAV.
    src = album_dir("n03")
    out = SCR / "music" / "n13" / "misc rips" / "lanterns (re-encoded)"
    out.mkdir(parents=True, exist_ok=True)
    for i, f in enumerate(sorted(src.glob("*.flac")), 1):
        if i == 2:
            dst = out / f"track{i}.wav"
            if not dst.exists():
                sh(["flac", "-s", "-d", "-f", "-o", dst, f])
            continue
        dst = out / f"track{i}.flac"
        if not dst.exists():
            tmp = out / f".tmp{i}.wav"
            sh(["flac", "-s", "-d", "-f", "-o", tmp, f])
            sh(["flac", "-s", "-0", "-f", f"-TTITLE=Lantern {i} (my tags)", "-TARTIST=O. Fenwick",
                f"-TTRACKNUMBER={i}", "-o", dst, tmp])
            tmp.unlink()
    # n14: the same again in a deflated ZIP, FLAC -5, other names and tags.
    z = SCR / "music" / "n14" / "Fenwick_PaperLanterns_web.zip"
    if not z.exists():
        tmpd = SCR / "music" / "n14" / ".tmp"
        tmpd.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(z, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for i, f in enumerate(sorted(src.glob("*.flac")), 1):
                wav = tmpd / f"{i}.wav"
                fl = tmpd / f"{i}.flac"
                sh(["flac", "-s", "-d", "-f", "-o", wav, f])
                sh(["flac", "-s", "-5", "-f", f"-TTITLE=PL{i}", "-TALBUM=paper lanterns", "-o", fl, wav])
                zf.write(fl, f"Paper Lanterns/{i:02d} PL{i}.flac")
        shutil.rmtree(tmpd)
    log("n13, n14: other files of n03's album")
    for node, rels in SAMPLE_COPIES.items():
        for r in rels:
            s = SAMPLES / r
            d = SCR / "music" / node / Path(r).name
            if not d.exists() or d.stat().st_size != s.stat().st_size:
                shutil.copyfile(s, d)
            log(f"{node}: copy of sample {Path(r).name[:40]}… ({s.stat().st_size >> 20} MiB)")
    log("prep done")


# ---------------------------------------------------------------------------------------------------------------
# Bring-up


def ensure_network():
    p = sh(["docker", "network", "inspect", NET], check=False)
    if p.returncode != 0:
        sh(["docker", "network", "create", "--internal", "--subnet", f"{SUBNET}.0/24",
            "-o", "com.docker.network.bridge.inhibit_ipv4=true", "-o", "com.docker.network.bridge.name=br-szn-hunt",
            "--label", LABEL, NET])
    info = json.loads(sh(["docker", "network", "inspect", NET]).stdout)[0]
    need(info["Internal"], "the test network is not internal")
    p = sh(["docker", "image", "inspect", IMAGE], check=False)
    if p.returncode != 0:
        sh(["docker", "tag", BASE_IMAGE, IMAGE])


def ensure_tmpfs(n):
    mb = n.opts.get("tmpfs_dl_mb")
    if not mb:
        return
    p = n.tmpfs_path()
    p.mkdir(parents=True, exist_ok=True)
    mounted = sh(["findmnt", "-n", "-o", "FSTYPE", p], check=False).stdout.decode().strip()
    if mounted != "tmpfs":
        sh(["sudo", "-n", "mount", "-t", "tmpfs", "-o", f"size={mb}m,uid={UID},gid={UID},mode=0755", "tmpfs", p])


def init_node(n):
    n.dir.mkdir(parents=True, exist_ok=True)
    (n.dir / "home").mkdir(exist_ok=True)
    # Docker (root) cannot make the download folder on the NFS share.
    n.dl.mkdir(parents=True, exist_ok=True)
    if n.state.get("key"):
        return
    p = sh(["docker", "run", "--rm", "--network", "none", "--user", f"{UID}:{UID}", "-e", "HOME=/data/home",
            "-v", f"{n.dir}:/data", "-v", f"{BIN}:/usr/local/bin/szn:ro", IMAGE,
            "szn", "--data-dir", "/data", "--json", "init", "--root-key-out", "/data/root.key"], timeout=120)
    v = json.loads(p.stdout.decode())
    n.state.update(key=v["identity"], device=v["device"])
    n.save_state()


def boot_addrs(all_nodes, exclude=None):
    out = []
    for b in all_nodes:
        if b.opts.get("boot") and b.peer_id and b.name != exclude:
            out += b.addrs()
    return out


def import_release(n, path, *flags, group=None):
    p = n.szn_raw("import", path, *flags, timeout=1800)
    need(p.returncode in (0, 3), f"{n.name}: import {path}: exit {p.returncode}: {p.stderr.decode()[-500:]}")
    review = json.loads(p.stdout.decode())
    need(not review.get("blocked"), f"{n.name}: import {path} blocked: {json.dumps(review)[:500]}")
    extra = ["--group", group] if group else []
    return n.szn("import", "--sign", str(review["id"]), *extra, timeout=600)


FOLLOWS = {
    # chain: n15 -> n04 -> n05 -> n06 -> n07
    "n15": ["n04"],
    "n04": ["n05"],
    "n05": ["n06"],
    "n06": ["n07"],
    # cycle: n07 -> n08 -> n09 -> n07
    "n07": ["n08"],
    "n08": ["n09"],
    "n09": ["n07"],
    # n03's album's other files: their holders follow n03 (to announce the version)
    "n13": ["n03"],
    "n14": ["n03"],
    # downloaders and sample holders
    "n16": ["n03", "n11", "n05"],
    "n12": ["n11"],
    "n11": ["n12"],
    "n10": ["n03", "n04"],
    "n03": ["n10"],
}
TRUSTS = {
    # follows of follows (one level): n04 trusts n08, so n15 (follows n04) replicates n08 but not n09 (trusted by n08)
    "n04": ["n08"],
    "n08": ["n09"],
    # n10 trusts n06; n03 follows n10 -> n03 replicates n06
    "n10": ["n06"],
    # n05 trusts n10: n16 (follows n05) replicates n10, n04 (follows n05, blocks n10) must not
    "n05": ["n10"],
}
BLOCKS = {
    # n04 blocks n10: n04 and n15 (follows n04) must not replicate n10, though n05 (followed by n04) trusts it
    "n04": ["n10"],
}


def cmd_up(args):
    ensure_network()
    all_nodes = nodes()
    t = time.time()
    for n in all_nodes:
        ensure_tmpfs(n)
    par(init_node, all_nodes)
    for n in all_nodes:
        need(n.key, f"{n.name}: no identity")
    # bootstraps first: n01 with none, n02 with n01
    boots = [n for n in all_nodes if n.opts.get("boot")]
    for b in boots:
        b.state["boot"] = boot_addrs(all_nodes, exclude=b.name)
        b.save_state()
        b.config(b.state["boot"])
        if b.cstate() == "missing":
            b.create()
        if not b.running():
            b.start()
        log(f"{b.name} up: {b.peer_id}")
    for n in all_nodes:
        if n.opts.get("boot"):
            continue
        n.state["boot"] = boot_addrs(all_nodes)
        n.save_state()
        n.config(n.state["boot"])
        if n.cstate() == "missing":
            n.create()

    def go(n):
        if not n.running():
            n.launch()
        return n.wait_ready()

    r = par(go, [n for n in all_nodes if not n.opts.get("boot")])
    for n, v in sorted(r.items(), key=lambda x: x[0].name):
        if isinstance(v, Exception):
            log(f"{n.name}: FAILED to start: {v}")
    log(f"all {len(all_nodes)} nodes started in {time.time() - t:.1f} s")
    if args.no_setup:
        return
    setup_libraries(all_nodes)
    setup_graph(all_nodes)


def setup_libraries(all_nodes):
    def lib(n):
        if n.state.get("lib_done"):
            return "kept"
        out = []
        if not n.music.exists() or not any(n.music.iterdir()):
            return "none"
        n.szn("library", "add", "/music", "--share")
        t = time.time()
        n.szn("library", "scan", timeout=3600, check=False)
        out.append(f"scan {time.time() - t:.0f} s")
        recs = {}
        if n.name in ALBUM_NODES:
            a = ALBUM_NODES[n.name]
            r = import_release(n, f"/music/{a[0]} - {a[1]}")
            recs["album"] = {"entry": r["entry"], "version": r["version"]}
        for i, rel in enumerate(SAMPLE_COPIES.get(n.name, [])):
            r = import_release(n, f"/music/{Path(rel).name}")
            recs[f"sample{i}"] = {"entry": r["entry"], "version": r["version"], "name": Path(rel).name}
        n.state["records"] = recs
        n.state["lib_done"] = True
        n.save_state()
        return f"{out}, records {list(recs)}"

    r = par(lib, all_nodes, workers=8)
    for n, v in sorted(r.items(), key=lambda x: x[0].name):
        log(f"{n.name} library: {v}")


def key_of(name):
    return N(name).key


def setup_graph(all_nodes):
    by = {n.name: n for n in all_nodes}

    def graph(n):
        if n.state.get("graph_done"):
            return "kept"
        n.szn("profile", "set", "--name", f"node {n.name}")
        for f in FOLLOWS.get(n.name, []):
            n.szn("follow", by[f].key)
        for f in TRUSTS.get(n.name, []):
            n.szn("trust", by[f].key)
        for f in BLOCKS.get(n.name, []):
            n.szn("block", by[f].key)
        n.state["graph_done"] = True
        n.save_state()
        return "ok"

    r = par(graph, all_nodes)
    for n, v in sorted(r.items(), key=lambda x: x[0].name):
        if isinstance(v, Exception):
            log(f"{n.name} graph: {v}")


# ---------------------------------------------------------------------------------------------------------------
# Network faults (inside the containers, as root: NET_ADMIN)


def netem(n, spec):
    """spec: e.g. 'delay 80ms 20ms loss 5%'; None clears."""
    if spec is None:
        n.net_exec("tc", "qdisc", "del", "dev", "eth0", "root", check=False)
    else:
        n.net_exec("tc", "qdisc", "replace", "dev", "eth0", "root", "netem", *spec.split())


def partition(side_a, side_b, heal=False):
    """Blackhole routes between two sets of nodes (both ways), also in paused containers. A container started again
    comes with a new network namespace, without its routes: `blackhole_to` puts them back."""
    op = "del" if heal else "add"
    for a in side_a:
        for b in side_b:
            a.net_exec("ip", "route", op, "blackhole", f"{b.ip}/32", check=False)
            b.net_exec("ip", "route", op, "blackhole", f"{a.ip}/32", check=False)


def blackhole_to(n, others):
    for o in others:
        n.net_exec("ip", "route", "replace", "blackhole", f"{o.ip}/32", check=False)


# ---------------------------------------------------------------------------------------------------------------
# Checks used by scenarios


IP_RE = re.compile(r"(?<![\d.])(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3})(?![\d.])")
IP6_RE = re.compile(r"/ip6/([0-9a-fA-F:]+)")
NET_OK = ipaddress.ip_network(f"{SUBNET}.0/24")


def outside_addrs(text):
    bad = {}
    for m in IP_RE.finditer(text):
        try:
            ip = ipaddress.ip_address(m.group(1))
        except ValueError:
            continue
        if ip in NET_OK or ip.is_loopback or ip.is_unspecified:
            continue
        bad[str(ip)] = bad.get(str(ip), 0) + 1
    for m in IP6_RE.finditer(text):
        try:
            ip = ipaddress.ip_address(m.group(1))
        except ValueError:
            continue
        if ip.is_loopback or ip.is_unspecified or ip.is_link_local:
            continue
        bad[str(ip)] = bad.get(str(ip), 0) + 1
    return bad


def cmd_check_isolation(args):
    ok = True
    for n in nodes():
        text = n.log_text()
        bad = outside_addrs(text)
        # version strings like 0.4.0.1 could match; show the line for each address
        lines = []
        for ip in list(bad)[:5]:
            for ln in text.splitlines():
                if ip in ln:
                    lines.append(ln[:200])
                    break
        sockets = ""
        if n.running():
            p = n.exec("ss", "-tunaH", check=False)
            sockets = p.stdout.decode()
        sbad = outside_addrs(sockets.replace("0.0.0.0", ""))
        peers = []
        if n.running():
            pv = n.szn("peers", check=False) or {}
            for p in pv.get("peers", []):
                peers.append(json.dumps(p))
        pbad = outside_addrs("\n".join(peers))
        if bad or sbad or pbad:
            ok = False
        log(f"{n.name}: log addrs outside the test net {bad or 'none'}; sockets {sbad or 'none'}; peers "
            f"{pbad or 'none'}" + ("".join(f"\n    {x}" for x in lines)))
    # the network itself
    probe = nodes()[0]
    if probe.running():
        for target in ("1.1.1.1/443", "192.168.1.1/80", "192.168.1.3/2049", "10.231.0.1/22"):
            p = probe.exec("bash", "-c", f"timeout 3 bash -c '</dev/tcp/{target}' && echo OPEN || echo closed",
                           check=False)
            res = p.stdout.decode().strip()
            log(f"probe from {probe.name} to {target}: {res}")
            if "OPEN" in res and not target.startswith("10.231.0.1"):
                ok = False
    log(f"isolation: {'OK' if ok else 'PROBLEM'}")
    return ok


# ---------------------------------------------------------------------------------------------------------------
# Other commands


def cmd_status(args):
    for n in nodes():
        s = n.cstate()
        extra = ""
        if s == "running":
            st = n.szn("status", check=False, timeout=30) or {}
            net = st.get("net") or {}
            extra = (f"peers {net.get('connected', net.get('peers'))} routing {net.get('routing_peers')} "
                     f"reach {((net.get('reach') or {}).get('reachability'))}")
            ps = n.proc_stats()
            if ps:
                extra += f" rss {ps['rss_kb'] >> 10} MiB thr {ps['threads']} fds {ps['fds']}"
        log(f"{n.name} {n.ip} {s:8} {extra}")


def cmd_szn(args):
    n = N(args.node)
    p = n.szn_raw(*args.args, json_out=args.json, timeout=args.timeout)
    sys.stdout.write(p.stdout.decode(errors="replace"))
    sys.stderr.write(p.stderr.decode(errors="replace"))
    return p.returncode


def cmd_down(args):
    for n in nodes():
        sh(["docker", "rm", "-f", n.cname], check=False)
    # the containers some scenarios add (n15old, n17) carry the same label
    extra = sh(["docker", "ps", "-aq", "--filter", f"label={LABEL}"], check=False).stdout.decode().split()
    if extra:
        sh(["docker", "rm", "-f", *extra], check=False)
    sh(["docker", "network", "rm", NET], check=False)
    tmp = DATA / "tmpfs"
    for p in sorted(tmp.iterdir()) if tmp.exists() else []:
        if sh(["findmnt", "-n", "-o", "FSTYPE", p], check=False).stdout.decode().strip() == "tmpfs":
            sh(["sudo", "-n", "umount", p], check=False)
    if args.images:
        sh(["docker", "image", "rm", IMAGE], check=False)
    if args.wipe:
        for n in nodes():
            if n.dir.exists() and str(n.dir).startswith(str(DATA)):
                shutil.rmtree(n.dir, ignore_errors=True)
            if n.dl.exists():
                shutil.rmtree(n.dl, ignore_errors=True)
    log("down")


def cmd_scenario(args):
    import scenarios  # noqa: PLC0415 - the scenarios live beside this file

    rc = 0
    for name in args.names:
        fn = getattr(scenarios, f"s_{name}")
        t = time.time()
        res = {"scenario": name, "started": time.strftime("%Y-%m-%d %H:%M:%S")}
        try:
            res.update(fn(args) or {})
            res["ok"] = res.get("ok", True)
        except Exception as e:  # noqa: BLE001
            import traceback

            res["ok"] = False
            res["error"] = f"{type(e).__name__}: {e}"
            res["trace"] = traceback.format_exc()[-3000:]
            log(f"scenario {name} FAILED: {e}")
            rc = 1
        res["seconds"] = round(time.time() - t, 1)
        out = SCR / "results" / f"{name}-{time.strftime('%Y%m%d-%H%M%S')}.json"
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(res, indent=1, default=str))
        log(f"scenario {name}: {'ok' if res['ok'] else 'FAILED'} in {res['seconds']} s -> {out}")
    return rc


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("prep")
    u = sub.add_parser("up")
    u.add_argument("--no-setup", action="store_true")
    sub.add_parser("check-isolation")
    sub.add_parser("status")
    s = sub.add_parser("szn")
    s.add_argument("node")
    s.add_argument("args", nargs=argparse.REMAINDER)
    s.add_argument("--json", action="store_true")
    s.add_argument("--timeout", type=int, default=600)
    d = sub.add_parser("down")
    d.add_argument("--wipe", action="store_true")
    d.add_argument("--images", action="store_true")
    sc = sub.add_parser("scenario")
    sc.add_argument("names", nargs="+")
    sc.add_argument("--runs", type=int, default=3)
    sc.add_argument("--minutes", type=int, default=60)
    sc.add_argument("--seed", type=int, default=None)
    args = ap.parse_args()
    fn = {"prep": cmd_prep, "up": cmd_up, "check-isolation": cmd_check_isolation, "status": cmd_status,
          "szn": cmd_szn, "down": cmd_down, "scenario": cmd_scenario}[args.cmd]
    r = fn(args)
    sys.exit(r if isinstance(r, int) else 0)


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    main()
