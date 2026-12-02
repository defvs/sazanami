#!/usr/bin/env python3
"""Network checks of Sazanami (18 to 28): nodes on several machines, driven over ssh (or locally) from a hosts file.

    python3 -I tools/nettest/nettest.py HOSTS.json --out DIR [--checks 18,20-23] [--setup-only | --teardown]
        [--keep] [--clean] [--fresh]

Checks: 18 bootstrap, 19 reachability, 20 relay, 21 feeds over the DHT, 22 paths, 23 downloads, 24 TOC lookup,
25 resume, 26 LAN (mDNS), 27 UPnP, 28 raw TCP throughput (only when asked). They run in the order 18, 19, 20, 24,
21, 22, 23, 25, 26, 27, 28: 24 before 21, while the nodes hold fewer connections. tools/nettest/README.md has the
hosts file format and what each check does.

Each invocation writes a run folder under --out (nettest.log, results.json, summary.txt, logs/<node>.daemon.log).
Every node keeps its own state on its host (<home>/nettest-state.json), so that --setup-only, --keep and
--teardown can be mixed across invocations.
"""

import argparse
import base64
import concurrent.futures as cf
import hashlib
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path

HERE = Path(__file__).resolve().parent
T0 = time.time()
_LOG_LOCK = threading.Lock()
_LOGF = None

NAMES = {
    18: "bootstrap",
    19: "reachability",
    20: "relay",
    21: "feeds over the DHT",
    22: "paths",
    23: "downloads",
    24: "TOC lookup",
    25: "resume",
    26: "LAN (mDNS)",
    27: "UPnP",
    28: "raw TCP throughput",
}
ORDER = [18, 19, 20, 24, 21, 22, 23, 25, 26, 27, 28]
DEFAULT_CHECKS = set(range(18, 28))

# Album seeds: a node's own album uses its seed (default: its position in the hosts file, from 1; keep them under
# 1000); the albums the checks make use seeds of their own above these bases.
LAN_SEED_BASE = 50_000
TOC_SEED_BASE = 100_000
RESUME_SEED_BASE = 200_000

NODE_KEYS = {
    "name", "ssh", "wrap", "bin", "upload", "home", "data", "config", "bootstrap", "bootstrap_addrs", "expect",
    "expect_relay", "album", "stop_if_exists", "site", "lan", "lan_config", "lan_netns", "tcp", "log_level",
}
RUN_KEYS = {"resume_album", "resume_rate", "resume_pause", "toc_album", "lan_album", "throughput_mb"}
DICT_KEYS = ("config", "album", "lan_config", "tcp")
BUILTIN = {
    "ssh": None, "wrap": [], "bin": None, "upload": None, "home": None, "data": None, "config": {},
    "bootstrap": False, "bootstrap_addrs": None, "expect": None, "expect_relay": None,
    "album": {"tracks": 3, "seconds": 60}, "stop_if_exists": None, "site": None, "lan": 0, "lan_config": {},
    "lan_netns": False,
    "tcp": {}, "log_level": "info",
}
RUN_BUILTIN = {
    "resume_album": {"tracks": 3, "seconds": 60}, "resume_rate": 2_000_000, "resume_pause": 20,
    "toc_album": {"tracks": 1, "seconds": 20}, "lan_album": {"tracks": 2, "seconds": 60}, "throughput_mb": 100,
}
# Check 26 with lan_netns: the LAN instances of a host share a private network namespace (loopback and a dummy
# interface with multicast), held by this process; they enter it with nsenter.
NETNS_HOLDER = "nettest-netns-holder"
NETNS_SCRIPT = ("ip link add nt0 type dummy && ip addr add 10.254.0.1/24 dev nt0 && ip link set nt0 multicast on "
                f"&& ip link set nt0 up && ip link set lo up && exec -a {NETNS_HOLDER} sleep 86400")

# Settings a LAN instance does not take from its node (it gets its own addresses, no bootstrap, mDNS on).
ADDR_KEYS = ("p2p_listen", "p2p_external", "bootstrap", "mdns", "upnp")

q = shlex.quote


def log(msg):
    line = f"[{time.time() - T0:7.1f}s] {msg}"
    with _LOG_LOCK:
        print(line, flush=True)
        if _LOGF:
            _LOGF.write(line + "\n")
            _LOGF.flush()


class Fail(Exception):
    """An operation failed or an expectation was not met."""


class Fatal(Fail):
    """A failure that waiting longer cannot fix."""


class Skip(Exception):
    """The hosts file lacks what the check needs."""


class Dropped(Exception):
    """The node was dropped from the run (its stop file exists)."""


def tail(text, n=600):
    text = (text or "").strip()
    return text[-n:] if text else "(no output)"


def first_line(script):
    lines = [x for x in script.strip().splitlines() if x.strip()]
    return (lines[0] if lines else "")[:200]


def wait_for(what, cond, timeout, every=1.0):
    """Calls cond() until it returns something true. Fail from cond() is retried (the last one is reported);
    Fatal and Dropped are not."""
    end = time.time() + timeout
    last = None
    while True:
        try:
            v = cond()
            if v:
                return v
        except Fatal:
            raise
        except Fail as e:
            last = e
        if time.time() > end:
            raise Fail(f"timed out after {timeout:.0f} s waiting for {what}" + (f" (last error: {last})" if last else ""))
        time.sleep(every)


def par(fn, items):
    """fn over items, in threads: [(item, result, exception)]."""
    items = list(items)
    if not items:
        return []
    with cf.ThreadPoolExecutor(max_workers=min(16, len(items))) as ex:
        futs = [ex.submit(fn, it) for it in items]
        out = []
        for it, f in zip(items, futs):
            try:
                out.append((it, f.result(), None))
            except Exception as e:
                out.append((it, None, e))
        return out


def par_all(fn, items):
    """par(), raising one Fail that names every node that failed (Dropped is raised as it is)."""
    res = par(fn, items)
    for _, _, e in res:
        if isinstance(e, Dropped):
            raise e
    errs = [(it, e) for it, _, e in res if e]
    if errs:
        raise Fail("; ".join(f"{getattr(it, 'name', it)}: {e}" for it, e in errs))
    return [r for _, r, _ in res]


def toml(cfg):
    return "".join(f"{k} = {json.dumps(v)}\n" for k, v in cfg.items() if v is not None)


def iso():
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def mb(n):
    return f"{(n or 0) / 1e6:.1f} MB"


def peer_of(text):
    """A peer ID from a peer ID or a multiaddr ending in /p2p/<id> (a relay circuit address: the relay's)."""
    if "/p2p/" not in (text or ""):
        return text
    parts = text.split("/")
    i = parts.index("p2p")
    return parts[i + 1]


def is_loopback(addr):
    return addr.startswith("/ip4/127.") or addr.startswith("/ip6/::1/")


PRIVATE = re.compile(r"^/ip4/(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.)"
                     r"|^/ip6/f[cd]")


def is_private(addr):
    return bool(PRIVATE.match(addr or ""))


def ip_port_proto(addr):
    """(ip, port, 'TCP'|'UDP') of /ip4/<ip>/tcp/<port>…, or None."""
    m = re.match(r"^/ip[46]/([^/]+)/(tcp|udp)/(\d+)", addr or "")
    return (m.group(1), int(m.group(3)), m.group(2).upper()) if m else None


# ---------------------------------------------------------------------------------------------------------------
# Hosts and nodes


class Host:
    """A machine: runs bash scripts there, locally or over ssh (one shared connection)."""

    SAFE = re.compile(r"^[A-Za-z0-9_./+@:-]+$")

    def __init__(self, key, name, ssh, ctl_dir):
        self.key = key
        self.name = name
        self.ssh = [os.path.expanduser(a) if a.startswith("~") else a for a in map(str, ssh)] if ssh else None
        self.ctl = os.path.join(ctl_dir, re.sub(r"[^A-Za-z0-9_-]", "_", name)) if ssh else None
        self._home = None
        self.lock = threading.Lock()
        self.sem = threading.BoundedSemaphore(8)  # sshd's MaxSessions is 10 by default

    @property
    def local(self):
        return self.ssh is None

    def dest(self):
        """The host part of the ssh destination."""
        d = self.ssh[-1]
        return d.split("@")[-1].strip("[]")

    def ssh_argv(self, extra=()):
        return [self.ssh[0], "-o", "ControlMaster=auto", "-o", f"ControlPath={self.ctl}", "-o", "ControlPersist=600",
                "-o", "BatchMode=yes", "-o", "ConnectTimeout=20", "-o", "ServerAliveInterval=15",
                "-o", "ServerAliveCountMax=4", *extra, *self.ssh[1:]]

    def bash(self, script, timeout=120, out_file=None):
        """Runs a bash script there: (exit code, stdout, stderr). The script comes on standard input (any login
        shell runs `bash -s`); its commands get /dev/null as theirs."""
        body = ("__nt() {\n" + script + "\n}\n__nt </dev/null\n").encode()
        argv = ["bash", "-s"] if self.local else self.ssh_argv() + ["bash -s"]
        with self.sem:
            try:
                if out_file:
                    with open(out_file, "wb") as f:
                        p = subprocess.run(argv, input=body, stdout=f, stderr=subprocess.PIPE, timeout=timeout)
                    out = ""
                else:
                    p = subprocess.run(argv, input=body, capture_output=True, timeout=timeout)
                    out = p.stdout.decode(errors="replace")
            except subprocess.TimeoutExpired:
                raise Fail(f"{self.name}: no answer in {timeout:.0f} s to: {first_line(script)}") from None
        err = p.stderr.decode(errors="replace")
        if not self.local and p.returncode == 255 and ("ssh:" in err or "Connection" in err or "Permission" in err):
            raise Fail(f"{self.name}: ssh failed: {tail(err, 400)}")
        return p.returncode, out, err

    def put(self, src, dst, timeout=1800):
        """Copies a local file there (through the same ssh connection), atomically, mode 755."""
        if self.local:
            shutil.copyfile(src, dst + ".part")
            os.chmod(dst + ".part", 0o755)
            os.replace(dst + ".part", dst)
            return
        if not self.SAFE.match(dst):
            raise Fail(f"{self.name}: {dst}: use a path of letters, digits and ._/+@:- only on remote hosts")
        with self.sem, open(src, "rb") as f:
            try:
                p = subprocess.run(self.ssh_argv() + [f"cat > {dst}.part"], stdin=f, capture_output=True,
                                   timeout=timeout)
            except subprocess.TimeoutExpired:
                raise Fail(f"{self.name}: copying {src} took over {timeout} s") from None
        if p.returncode:
            raise Fail(f"{self.name}: copying {src} to {dst}: exit {p.returncode}: {tail(p.stderr.decode())}")
        rc, _, err = self.bash(f"chmod 755 {q(dst)}.part && mv -f {q(dst)}.part {q(dst)}", 60)
        if rc:
            raise Fail(f"{self.name}: installing {dst}: {tail(err)}")

    def home(self):
        with self.lock:
            if self._home is None:
                if self.local:
                    self._home = os.path.expanduser("~")
                else:
                    rc, out, err = self.bash('printf "%s" "$HOME"', 60)
                    if rc or not out.startswith("/"):
                        raise Fail(f"{self.name}: cannot read $HOME: exit {rc}: {tail(err)}")
                    self._home = out.strip()
            return self._home

    def expand(self, p):
        p = str(p)
        return self.home() + p[1:] if p == "~" or p.startswith("~/") else p

    def close(self):
        if not self.local and self.ctl and os.path.exists(self.ctl):
            subprocess.run(self.ssh_argv(["-O", "exit"]), capture_output=True, timeout=15)


class Node:
    """One daemon: its host, folders, settings and state (kept on the host in <home>/nettest-state.json)."""

    def __init__(self, run, spec, host, parent=None):
        self.run = run
        self.spec = spec
        self.host = host
        self.parent = parent
        self.root = parent or self
        self.name = spec["name"]
        self.dropped = False
        self.broken = None
        self.st = {}
        self.pid = None
        self.launch_pid = None
        self.t_launch = None
        self.t_ready = None
        self.peer_id = None
        self.key = None
        self.fresh = False
        self.boot_measure = None
        self.extra_pids = []
        self.netns = None
        self.lock = threading.RLock()
        self.album_spec = spec["album"] or None
        self.bootstrap = bool(spec["bootstrap"])
        self.expect = spec["expect"]
        self.expect_relay = spec["expect_relay"] if spec["expect_relay"] is not None else spec["expect"] == "private"
        self.site = spec["site"] or ("local" if host.local else host.dest())
        self.resolved = False

    def resolve(self):
        if self.resolved:
            return
        s = self.spec
        self.home = self.host.expand(s["home"]).rstrip("/")
        self.data = self.host.expand(s["data"] or f"{s['home']}/data").rstrip("/")
        self.bin = self.host.expand(s["bin"]).rstrip("/")
        self.wrap = [str(w) for w in s["wrap"]]
        if self.parent and self.parent.netns:
            self.wrap += ["nsenter", "-t", str(self.parent.netns), "-U", "-n", "--preserve-credentials", "--"]
        self.dl = f"{self.home}/dl"
        self.log_path = f"{self.home}/daemon.log"
        self.state_path = f"{self.home}/nettest-state.json"
        self.resolved = True

    # ---- running things there

    def check(self):
        if self.root.dropped:
            raise Dropped(self.root.name)

    def sh(self, script, timeout=120, out_file=None, unchecked=False):
        if not unchecked:
            self.check()
        return self.host.bash(script, timeout, out_file)

    def must(self, script, timeout=120, what=None):
        rc, out, err = self.sh(script, timeout)
        if rc:
            raise Fail(f"{self.name}: {what or first_line(script)}: exit {rc}: {tail(err)}")
        return out

    def prefix(self):
        return " ".join(q(w) for w in self.wrap)

    def cmd(self, argv):
        return f"cd {q(self.home)} && exec {self.prefix()} {' '.join(q(str(a)) for a in argv)}"

    def szn_raw(self, *args, json_out=True, timeout=120):
        argv = [f"{self.bin}/szn", "--data-dir", self.data] + (["--json"] if json_out else []) + list(args)
        return self.sh(self.cmd(argv), timeout)

    def szn(self, *args, json_out=True, timeout=120, ok=(0,)):
        rc, out, err = self.szn_raw(*args, json_out=json_out, timeout=timeout)
        if rc not in ok:
            raise Fail(f"{self.name}: szn {' '.join(map(str, args))[:200]}: exit {rc}: {tail(err)}")
        if not json_out:
            return out
        try:
            return json.loads(out) if out.strip() else None
        except json.JSONDecodeError:
            raise Fail(f"{self.name}: szn {' '.join(map(str, args))[:200]}: not JSON: {out[:300]!r}") from None

    def write_file(self, path, text):
        b = base64.b64encode(text.encode()).decode()
        self.must(f"printf '%s' {b} | base64 -d > {q(path)}.tmp && mv -f {q(path)}.tmp {q(path)}", 60,
                  f"writing {path}")

    def load_state(self):
        rc, out, _ = self.sh(f"cat {q(self.state_path)} 2>/dev/null", 60)
        try:
            self.st = json.loads(out) if rc == 0 and out.strip() else {}
        except json.JSONDecodeError:
            self.st = {}

    def save_state(self):
        with self.lock:
            self.write_file(self.state_path, json.dumps(self.st, indent=1, sort_keys=True))

    # ---- the daemon

    @property
    def marker(self):
        return f"--data-dir {self.data} daemon"

    def _alive_fn(self):
        return (f"m={q(self.marker)}\n"
                "alive() { c=$(tr '\\0' ' ' < /proc/$1/cmdline 2>/dev/null) || return 1; "
                'case "$c" in *"$m"*) return 0;; esac; return 1; }\n')

    def _pid_script(self):
        lp = self.launch_pid or ""
        return (f"pid=$(grep -o '\"pid\": *[0-9]*' {q(self.data)}/api.json 2>/dev/null | grep -o '[0-9]*$')\n"
                f'[ -n "$pid" ] && alive "$pid" || pid={lp}\n')

    def daemon_pid(self, unchecked=False):
        """The PID of this node's running daemon (from api.json, or the one this run launched), checked against
        /proc/<pid>/cmdline; None when it is not running."""
        script = self._alive_fn() + self._pid_script() + '[ -n "$pid" ] && alive "$pid" && echo "$pid"; exit 0'
        rc, out, _ = self.sh(script, 60, unchecked=unchecked)
        out = out.strip()
        return int(out) if out.isdigit() else None

    def pid_alive(self, pid):
        rc, _, _ = self.sh(self._alive_fn() + f"alive {int(pid)}", 60)
        return rc == 0

    def kill9(self):
        """kill -9 of the daemon, by its PID (checked against its command line)."""
        pid = self.daemon_pid()
        if not pid:
            raise Fail(f"{self.name}: no daemon to kill")
        self.must(self._alive_fn() + f"alive {pid} || exit 3\nkill -KILL {pid}", 60, f"kill -9 {pid}")
        wait_for(f"{self.name}'s daemon {pid} to die", lambda: not self.pid_alive(pid), 30, every=0.3)
        return pid

    def launch(self):
        script = (f"cd {q(self.home)} || exit 1\n"
                  f"rm -f {q(self.data)}/api.json\n"
                  f'echo "--- nettest: daemon start $(date -u +%Y-%m-%dT%H:%M:%SZ)" >> {q(self.log_path)}\n'
                  f"nohup {self.prefix()} env SZN_LOG={q(self.spec['log_level'])} {q(self.bin + '/szn')} "
                  f"--data-dir {q(self.data)} daemon >> {q(self.log_path)} 2>&1 < /dev/null &\n"
                  "echo $!")
        out = self.must(script, 60, "starting the daemon")
        self.launch_pid = int(out.split()[-1])
        self.t_launch = time.time()
        self.pid = None

    def log_tail(self, n=15):
        rc, out, _ = self.sh(f"tail -n {n} {q(self.log_path)}", 30)
        return out.strip()

    def wait_ready(self, timeout=180):
        def ready():
            rc, out, err = self.szn_raw("status", timeout=30)
            if rc == 0:
                st = json.loads(out)
                net = st.get("net") or {}
                return st if net.get("running") and net.get("listen") else None
            if not self.pid_alive(self.launch_pid):
                raise Fatal(f"{self.name}: the daemon exited at start; its log ends with:\n{self.log_tail()}")
            return None

        st = wait_for(f"{self.name}'s daemon to start", ready, timeout, every=0.5)
        self.t_ready = time.time()
        return st

    def start(self, timeout=180):
        self.launch()
        st = self.wait_ready(timeout)
        self.pid = self.daemon_pid()
        self.took(st)
        return st

    def took(self, st):
        self.peer_id = st["net"]["peer_id"]
        self.key = st["identity"]
        self.run.by_peer[self.peer_id] = self

    def stop_script(self, grace):
        return (self._alive_fn() + self._pid_script()
                + '[ -n "$pid" ] && alive "$pid" || { echo none; exit 0; }\n'
                + f"cd {q(self.home)} && timeout 30 {self.prefix()} {q(self.bin + '/szn')} --data-dir {q(self.data)} "
                  "stop >/dev/null 2>&1\n"
                + f'for i in $(seq 1 {int(grace * 2)}); do alive "$pid" || {{ echo stopped; exit 0; }}; sleep 0.5; done\n'
                + 'kill -TERM "$pid"; for i in $(seq 1 20); do alive "$pid" || { echo terminated; exit 0; }; '
                  "sleep 0.5; done\n"
                + 'kill -KILL "$pid"; echo killed')

    def stop(self, grace=60, unchecked=False):
        """szn stop; after `grace` seconds SIGTERM, then SIGKILL, by PID. Returns how it ended."""
        rc, out, err = self.sh(self.stop_script(grace), grace + 90, unchecked=unchecked)
        how = (out.strip().splitlines() or ["?"])[-1]
        if how in ("terminated", "killed"):
            log(f"{self.name}: the daemon did not stop within {grace} s of szn stop: {how}")
        self.pid = None
        return how

    def start_netns(self):
        """Starts the holder of this host's private network namespace for LAN instances: its PID."""
        out = self.must(f"cd {q(self.home)} || exit 1\nnohup {self.prefix()} unshare -rn bash -c {q(NETNS_SCRIPT)} "
                        f"> {q(self.home)}/netns.log 2>&1 < /dev/null &\necho $!", 60, "starting the namespace holder")
        pid = int(out.split()[-1])
        self.extra_pids.append((pid, NETNS_HOLDER))

        def up():
            rc, out, _ = self.sh(f"tr '\\0' ' ' < /proc/{pid}/cmdline 2>/dev/null", 30)
            if rc:
                log_text = self.sh(f"cat {q(self.home)}/netns.log", 30)[1]
                raise Fatal(f"{self.name}: the namespace holder exited: {tail(log_text)}")
            return NETNS_HOLDER in out

        wait_for(f"{self.name}'s network namespace", up, 30, every=0.2)
        self.netns = pid
        return pid

    def kill_extras(self, unchecked=False):
        for pid, pattern in self.extra_pids:
            self.sh(f"c=$(tr '\\0' ' ' < /proc/{int(pid)}/cmdline 2>/dev/null) || exit 0\n"
                    f'case "$c" in *{q(pattern)}*) kill -KILL {int(pid)};; esac', 30, unchecked=unchecked)
        self.extra_pids = []
        self.netns = None

    def status(self):
        return self.szn("status", timeout=60)

    def reach(self):
        return self.status()["net"]["reach"]

    def peers(self):
        return self.szn("peers", timeout=60)["peers"]

    def paths(self):
        return self.reach()["paths"]

    # ---- setting up

    def wipe(self, unchecked=False):
        """Deletes home and data, only when they hold the harness's marker file: the folders deleted."""
        gone = []
        for d in sorted({self.data, self.home}, key=len, reverse=True):
            if len(Path(d).parts) < 4:
                raise Fail(f"{self.name}: refusing to delete {d} (too close to /)")
            script = (f"d={q(d)}\n[ -e \"$d\" ] || exit 0\n"
                      '[ -f "$d/.nettest-home" ] || { echo "no .nettest-home marker in $d"; exit 5; }\n'
                      'rm -rf -- "$d" && echo deleted')
            rc, out, err = self.sh(script, 600, unchecked=unchecked)
            if rc:
                raise Fail(f"{self.name}: not deleting {d}: {tail(out + err)}")
            if "deleted" in out:
                gone.append(d)
        return gone

    def prepare(self, fresh=False):
        """Folders, binaries, identity and album rip (each only when missing)."""
        if fresh:
            self.stop()
            self.wipe()
        h, d, dl = q(self.home), q(self.data), q(self.dl)
        self.must(f"mkdir -p {h} {d} {dl} {h}/rips {h}/scratch && touch {h}/.nettest-home {d}/.nettest-home\n"
                  f"[ -f {dl}/nettest-keep.txt ] || echo 'Keeps this library folder from ever being empty "
                  f"(tools/nettest/README.md).' > {dl}/nettest-keep.txt", 60, "making the folders")
        self.run.upload(self)
        self.load_state()
        rc, out, _ = self.sh(f"ls {d}/identities 2>/dev/null | head -n 1", 60)
        if not out.strip():
            self.must(f"rm -f {h}/root.key", 30)
            v = self.szn("init", "--root-key-out", f"{self.home}/root.key", "--label", f"nettest {self.name}")
            self.st = {"key": v["identity"], "created": iso()}
            self.fresh = True
            self.save_state()
        self.key = self.st.get("key")
        if self.album_spec:
            a = self.album_spec
            self.make_rip(f"{self.home}/rips", self.album_name, a["seed"], a["tracks"], a["seconds"])

    @property
    def album_name(self):
        return f"nt-{self.name}-s{self.album_spec['seed']}"

    def make_rip(self, parent, name, seed, tracks, seconds):
        """A synthetic CD rip (szn-fixtures) at parent/name, made once."""
        d, done = f"{parent}/{name}", f"{parent}/.{name}.done"
        rc, _, _ = self.sh(f"[ -f {q(done)} ] && [ -d {q(d)} ]", 30)
        if rc:
            self.must(f"rm -rf {q(d)} && mkdir -p {q(parent)}", 60)
            self.must(self.cmd([f"{self.bin}/szn-fixtures", parent, "--album", name, seed, tracks, seconds]), 900,
                      f"szn-fixtures {name}")
            self.must(f"touch {q(done)}", 30)
        return d

    def import_rip(self, path, *sign_flags):
        r = self.szn("import", path, timeout=900, ok=(0, 3))
        if r.get("blocked"):
            raise Fail(f"{self.name}: the import of {path} is blocked: "
                       f"{[f.get('kind') for f in r.get('findings', []) if f.get('severity') == 'block']}")
        return self.szn("import", "--sign", str(r["id"]), *sign_flags, timeout=900)

    @property
    def album(self):
        return self.st.get("album") or {}

    def ensure_album(self):
        a = self.album_spec
        if not a or (self.album.get("seed") == a["seed"] and self.album.get("version")):
            return
        path = f"{self.home}/rips/{self.album_name}"
        s = self.import_rip(path, "--share")
        self.st["album"] = {"seed": a["seed"], "tracks": a["tracks"], "seconds": a["seconds"], "dir": path,
                            "entry": s["entry"], "version": s["version"], "title": f"Synthetic Album {a['seed']}"}
        self.save_state()
        log(f"{self.name}: imported {self.album['title']} ({a['tracks']} tracks of {a['seconds']} s): "
            f"version {s['version'][:12]}")

    def base_config(self, bootstrap):
        c = {"api_listen": "127.0.0.1:0", "mdns": False, "upnp": False, "accuraterip": False,
             "download_dir": self.dl, "sync_interval_secs": 15, "announce_tick_secs": 2, "rescan_minutes": 0,
             "watch": False, "track_cache_bytes": 256 << 20, "outboard_cache_bytes": 64 << 20,
             "entry_cache_bytes": 64 << 20}
        c.update(self.spec["config"])
        if "bootstrap" not in self.spec["config"]:
            c["bootstrap"] = list(bootstrap or [])
        return c

    def apply_config(self, cfg):
        self.write_file(f"{self.data}/config.toml", toml(cfg))

    def ensure_running(self, bootstrap, measure=None):
        """Starts the daemon unless it runs; with `measure` (bootstrap peer IDs), times its first connection."""
        pid = self.daemon_pid()
        if pid:
            self.pid = pid
            self.took(self.status())
            log(f"{self.name}: daemon already running (PID {pid}), peer {self.peer_id[-8:]}")
            return False
        cfg = self.base_config(bootstrap)
        self.st["config"] = cfg
        self.save_state()
        self.apply_config(cfg)
        self.start()
        log(f"{self.name}: daemon up (PID {self.pid}) in {self.t_ready - self.t_launch:.1f} s, "
            f"peer {self.peer_id[-8:]}, key {self.key[:16]}…")
        if measure:
            self.boot_measure = self.measure_bootstrap(measure)
        return True

    def restart(self, **over):
        """Stops the daemon and starts it with its settings plus `over` (None removes a key)."""
        self.stop()
        cfg = dict(self.st["config"])
        for k, v in over.items():
            cfg[k] = v
        self.apply_config(cfg)
        return self.start()

    def measure_bootstrap(self, boot_ids, timeout=120):
        """Seconds from the daemon's launch to its first connection to a bootstrap node and to routing peers > 0."""
        t0 = self.t_launch
        conn = rout = None
        net = {}
        while time.time() - t0 < timeout:
            net = self.status()["net"]
            now = time.time() - t0
            if rout is None and net.get("routing_peers", 0) > 0:
                rout = now
            if conn is None and boot_ids & {p["peer"] for p in self.peers()}:
                conn = now
            if conn is not None and rout is not None:
                break
            time.sleep(0.5)
        m = {"fresh": self.fresh, "ready_s": round(self.t_ready - t0, 2), "connect_s": conn and round(conn, 2),
             "routing_s": rout and round(rout, 2), "routing_peers": net.get("routing_peers"),
             "connected": net.get("connected"), "at": iso()}
        self.st["boot_measure"] = m
        self.save_state()
        return m

    # ---- library and downloads

    def has_entry(self, entry, title):
        hits = self.szn("search", title, "--limit", "100", timeout=60) or []
        return any(h.get("entry") == entry for h in hits)

    def follow(self, key):
        """Follows and trusts a key (trust: so that this node announces what it downloads of theirs)."""
        fl = self.st.setdefault("follows", [])
        if key in fl:
            return False
        self.szn("follow", key)
        self.szn("trust", key, "--reason", "nettest")
        fl.append(key)
        self.save_state()
        return True

    def jobs(self):
        return self.szn("downloads", timeout=60)["downloads"]

    def job(self, jid):
        for d in self.jobs():
            if d["id"] == jid:
                return d
        raise Fail(f"{self.name}: no download {jid}")

    def forget_version(self, version):
        """Deletes what earlier runs downloaded of a version and rescans, so that it is fetched again."""
        outs = self.st.setdefault("outputs", {}).pop(version, [])
        gone = [o for o in outs if o.startswith(self.dl + "/")]
        if not gone:
            return
        self.must("rm -rf -- " + " ".join(q(o) for o in gone), 300)
        self.szn("library", "scan", timeout=900)
        self.save_state()

    def remember_output(self, version, output):
        self.st.setdefault("outputs", {}).setdefault(version, []).append(output)
        self.save_state()


# ---------------------------------------------------------------------------------------------------------------
# The hosts file


def merge(base, over):
    out = dict(base)
    for k, v in over.items():
        if k in DICT_KEYS and isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = {**out[k], **v}
        else:
            out[k] = v
    return out


def load_hosts(path):
    doc = json.loads(Path(path).read_text())
    bad = [k for k in doc if k not in ("nodes", "defaults") and not k.startswith("_")]
    if bad:
        raise SystemExit(f"{path}: unknown keys {bad} (nodes, defaults; keys starting with _ are comments)")
    defaults = doc.get("defaults", {})
    bad = [k for k in defaults if k not in NODE_KEYS | RUN_KEYS and not k.startswith("_")]
    if bad:
        raise SystemExit(f"{path}: unknown keys in defaults: {bad}")
    run_cfg = merge(RUN_BUILTIN, {k: v for k, v in defaults.items() if k in RUN_KEYS})
    node_defaults = merge(BUILTIN, {k: v for k, v in defaults.items() if k in NODE_KEYS})
    specs, names, seeds = [], set(), {}
    for i, raw in enumerate(doc.get("nodes") or []):
        bad = [k for k in raw if k not in NODE_KEYS and not k.startswith("_")]
        if bad:
            raise SystemExit(f"{path}: node {raw.get('name', i)}: unknown keys {bad}")
        s = merge(node_defaults, {k: v for k, v in raw.items() if not k.startswith("_")})
        s = {k: v for k, v in s.items() if not k.startswith("_")}
        s["config"] = {k: v for k, v in s["config"].items() if not k.startswith("_")}
        name = s.get("name")
        if not name or not re.match(r"^[A-Za-z0-9_-]+$", name) or name in names:
            raise SystemExit(f"{path}: node {i}: a unique name of letters, digits, _ and - is needed ({name!r})")
        names.add(name)
        for k in ("home", "bin"):
            if not s.get(k):
                raise SystemExit(f"{path}: node {name}: {k} is needed")
        for k in ("home", "data", "bin"):
            if s.get(k):
                s[k] = str(s[k]).replace("{name}", name)
        if s["expect"] not in (None, "public", "private", "unknown"):
            raise SystemExit(f"{path}: node {name}: expect is public, private or unknown")
        if s["album"]:
            s["album"] = dict(s["album"])
            s["album"].setdefault("seed", i + 1)
            if s["album"]["seed"] in seeds:
                raise SystemExit(f"{path}: nodes {seeds[s['album']['seed']]} and {name} have the same album seed")
            seeds[s["album"]["seed"]] = name
        s["index"] = i
        specs.append(s)
    if not specs:
        raise SystemExit(f"{path}: no nodes")
    return specs, run_cfg


def fill(v, i):
    """{i} in the strings of a LAN instance's settings."""
    if isinstance(v, str):
        return v.replace("{i}", str(i))
    if isinstance(v, list):
        return [fill(x, i) for x in v]
    if isinstance(v, dict):
        return {k: fill(x, i) for k, x in v.items()}
    return v


# ---------------------------------------------------------------------------------------------------------------
# A run


class Run:
    def __init__(self, args, specs, run_cfg):
        self.args = args
        self.run_cfg = run_cfg
        self.out = Path(args.out).resolve()
        stamp = time.strftime("%Y%m%d-%H%M%S")
        self.dir = self.out / f"run-{stamp}"
        n = 1
        while self.dir.exists():
            n += 1
            self.dir = self.out / f"run-{stamp}-{n}"
        (self.dir / "logs").mkdir(parents=True)
        ctl = self.dir / "ssh"
        if len(str(ctl)) > 70:  # a unix socket path is at most 107 bytes, and ssh adds a suffix while making it
            base = os.environ.get("XDG_RUNTIME_DIR") or "/tmp"
            ctl = Path(base) / f"nettest-ssh-{os.getpid()}"
            (self.dir / "ssh-control-path.txt").write_text(f"{ctl}\n")
        ctl.mkdir(parents=True, exist_ok=True)
        os.chmod(ctl, 0o700)
        self.ctl = ctl
        self.hosts = {}
        self.nodes = []
        self.by_peer = {}
        self.results = {}
        self.lock = threading.Lock()
        self.done = False
        self._lan = None
        self.uploaded = set()
        self.upload_locks = {}
        self.hashes = {}
        self.started = iso()
        for s in specs:
            key = json.dumps(s["ssh"])
            host = self.hosts.get(key) or self.hosts.setdefault(key, Host(key, s["name"], s["ssh"], str(ctl)))
            self.nodes.append(Node(self, s, host))
        self.by_name = {n.name: n for n in self.nodes}

    def node(self, name):
        if name not in self.by_name:
            raise SystemExit(f"no node {name!r} in the hosts file")
        return self.by_name[name]

    def active(self):
        return [n for n in self.nodes if not n.dropped and not n.broken]

    def nm(self, peer):
        n = self.by_peer.get(peer)
        return n.name if n else f"{peer[:6]}…{peer[-4:]}" if peer else "?"

    # ---- the stop files

    def start(self):
        for n in self.nodes:
            p = n.spec["stop_if_exists"]
            if p and os.path.exists(p):
                self.drop(n, f"{p} exists")
        for n, _, e in par(lambda n: n.resolve(), [n for n in self.nodes if not n.dropped]):
            if e:
                n.broken = f"cannot reach its host: {e}"
                log(f"{n.name}: {n.broken}")
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        while not self.done:
            self.check_stops()
            time.sleep(2)

    def check_stops(self):
        for n in self.nodes:
            p = n.spec["stop_if_exists"]
            if p and not n.dropped and os.path.exists(p):
                self.drop(n, f"{p} exists")

    def drop(self, n, why):
        with self.lock:
            if n.dropped:
                return
            n.dropped = True
        log(f"dropping node {n.name} from the run: {why}; stopping its processes")
        try:
            n.resolve()
            for inst in [n] + [i for i in self.lan_nodes() if i.parent is n]:
                how = inst.stop(grace=10, unchecked=True)
                if how != "none":
                    log(f"{inst.name}: daemon {how}")
            n.kill_extras(unchecked=True)
        except Exception as e:
            log(f"{n.name}: stopping its processes: {e}")

    # ---- binaries

    def upload(self, node):
        up = node.spec["upload"]
        if not up:
            return
        up = os.path.expanduser(up)
        key = (node.host.key, node.bin)
        with self.lock:
            lock = self.upload_locks.setdefault(key, threading.Lock())
        with lock:
            if key not in self.uploaded:
                self._upload(node, up)
                self.uploaded.add(key)

    def _upload(self, node, up):
        node.must(f"mkdir -p {q(node.bin)}", 60)
        for f in ("szn", "szn-fixtures"):
            src = os.path.join(up, f)
            if not os.path.isfile(src):
                raise Fail(f"{node.name}: upload: {src} not found")
            dst = f"{node.bin}/{f}"
            if node.host.local and os.path.exists(dst) and os.path.samefile(src, dst):
                continue
            with self.lock:
                if src not in self.hashes:
                    self.hashes[src] = sha256(src)
            rc, out, _ = node.sh(f"sha256sum {q(dst)} 2>/dev/null", 120)
            if out.split()[:1] == [self.hashes[src]]:
                continue
            log(f"{node.name}: copying {f} ({os.path.getsize(src) / 1e6:.0f} MB) to {node.host.name}:{node.bin}")
            node.host.put(src, dst)

    # ---- LAN instances (check 26)

    def lan_nodes(self):
        if self._lan is not None:
            return self._lan
        groups = []
        for n in self.nodes:
            one = []
            for i in range(1, int(n.spec["lan"] or 0) + 1):
                s = dict(n.spec)
                cfg = {k: v for k, v in n.spec["config"].items() if k not in ADDR_KEYS}
                cfg.update({"bootstrap": [], "mdns": True, "upnp": False, "p2p_listen": ["/ip4/0.0.0.0/tcp/0"]})
                cfg.update(fill(n.spec["lan_config"], i))
                album = dict(self.run_cfg["lan_album"], seed=LAN_SEED_BASE + (n.spec["index"] + 1) * 10 + i)
                s.update(name=f"{n.name}-lan{i}", home=f"{n.spec['home']}/lan{i}",
                         data=f"{n.spec['data'] or n.spec['home'] + '/data'}-lan{i}", config=cfg, album=album,
                         bootstrap=False, upload=None, lan=0)
                one.append(Node(self, s, n.host, parent=n))
            if one:
                groups.append(one)
        # Interleaved by host, so that the first two instances are on two machines when there are two.
        self._lan = [g[k] for k in range(max((len(g) for g in groups), default=0)) for g in groups if k < len(g)]
        return self._lan

    def lan_by_name(self, name):
        return next((i for i in (self._lan or []) if i.name == name), None)

    # ---- results

    def record(self, n, status, summary, data, secs):
        self.results[n] = {"check": n, "name": NAMES[n], "status": status, "summary": summary, "data": data,
                           "seconds": round(secs, 1)}
        log(f"check {n} ({NAMES[n]}): {status.upper()}: {summary}")
        self.write_results()

    def write_results(self):
        nodes = {}
        for n in self.nodes:
            nodes[n.name] = {"host": n.host.name, "site": n.site, "expect": n.expect, "bootstrap": n.bootstrap,
                             "peer_id": n.peer_id, "key": n.key, "album": n.st.get("album"),
                             "dropped": n.dropped, "broken": n.broken}
        doc = {"started": self.started, "finished": iso() if self.done else None, "args": vars(self.args),
               "nodes": nodes, "checks": {str(k): v for k, v in sorted(self.results.items())}}
        (self.dir / "results.json").write_text(json.dumps(doc, indent=1, default=str))
        (self.dir / "summary.txt").write_text(self.summary())

    def summary(self):
        lines = [f"nettest run {self.dir.name}"]
        for n in self.nodes:
            if n.dropped or n.broken:
                lines.append(f"  node {n.name}: {'dropped (stop file)' if n.dropped else 'BROKEN: ' + n.broken}")
        for k in ORDER:
            r = self.results.get(k)
            if r:
                lines.append(f"  check {k:2} {r['name']:<20} {r['status'].upper():<5} {r['summary']}")
        counts = {s: sum(r["status"] == s for r in self.results.values()) for s in ("pass", "fail", "skip", "error")}
        lines.append("  " + ", ".join(f"{v} {k}" for k, v in counts.items()))
        return "\n".join(lines) + "\n"

    def collect_logs(self, nodes):
        for n in nodes:
            if not n.resolved or n.root.dropped:
                continue
            dst = self.dir / "logs" / f"{n.name}.daemon.log"
            part = dst.with_name(dst.name + ".part")
            try:
                rc, _, _ = n.host.bash(f"[ -f {q(n.log_path)} ] && cat {q(n.log_path)}", 600, out_file=part)
                if rc == 0:
                    part.replace(dst)  # a later copy replaces an earlier one; a missing log leaves it
                else:
                    part.unlink()
            except Fail as e:
                part.unlink(missing_ok=True)
                log(f"{n.name}: copying its log: {e}")


# ---------------------------------------------------------------------------------------------------------------
# Setup and teardown


def boot_addrs(b):
    """The addresses the other nodes get for a bootstrap node."""
    if b.spec["bootstrap_addrs"]:
        return [a if "/p2p/" in a else f"{a}/p2p/{b.peer_id}" for a in b.spec["bootstrap_addrs"]]
    st = b.status()
    ext = [f"{a}/p2p/{b.peer_id}" for a in b.spec["config"].get("p2p_external") or []]
    all_local = all(n.host.local for n in b.run.nodes)
    out = []
    for a in ext + st["net"]["listen"]:
        if "/p2p-circuit" in a or (is_loopback(a) and not all_local) or a in out:
            continue
        out.append(a)
    return out


def setup(run):
    def failed(res, what):
        for n, _, e in res:
            if e and not isinstance(e, Dropped):
                n.broken = f"{what}: {e}"
                log(f"{n.name}: BROKEN: {n.broken}")
                if not isinstance(e, Fail):
                    traceback.print_exception(e)

    failed(par(lambda n: n.prepare(fresh=run.args.fresh), run.active()), "setup")
    boots = [n for n in run.active() if n.bootstrap]
    failed(par(lambda n: n.ensure_running([]), boots), "start")
    boots = [n for n in boots if n in run.active()]
    addrs = []
    for b in boots:
        addrs += boot_addrs(b)
    if boots:
        log(f"bootstrap addresses: {addrs}")
    ids = {b.peer_id for b in boots}
    others = [n for n in run.active() if not n.bootstrap]
    failed(par(lambda n: n.ensure_running(addrs, measure=ids), others), "start")
    failed(par(lambda n: n.ensure_album(), run.active()), "import")
    run.write_results()
    if not run.active():
        raise Fail("no node is up")


def teardown(run, clean):
    nodes = [n for n in run.nodes if n.resolved and not n.dropped]
    lans = [i for i in run.lan_nodes() if not i.root.dropped and not i.root.broken]
    for i in lans:
        i.resolve()
    for n, how, e in par(lambda n: n.stop(), nodes + lans):
        if e:
            log(f"{n.name}: stopping: {e}")
        elif how != "none":
            log(f"{n.name}: daemon {how}")
    for n in nodes:
        try:
            n.kill_extras()
        except Exception as e:
            log(f"{n.name}: {e}")
    run.collect_logs(nodes + lans)
    if clean:
        for n, gone, e in par(lambda n: n.wipe(), lans + nodes):
            if e:
                log(f"{n.name}: cleaning: {e}")
            elif gone:
                log(f"{n.name}: deleted {' and '.join(sorted(gone))}")


# ---------------------------------------------------------------------------------------------------------------
# Shared steps


def sync_until(x, wanted, t0, timeout):
    """Syncs x until it holds every record in wanted ({name: (entry, title)}): {name: seconds since t0}."""
    found = {}
    end = time.time() + timeout
    while True:
        for name, (entry, title) in wanted.items():
            if name not in found and x.has_entry(entry, title):
                found[name] = round(time.time() - t0, 1)
        if len(found) == len(wanted) or time.time() > end:
            return found
        try:
            x.szn("sync", timeout=180)
        except Fail as e:
            log(f"{x.name}: sync: {e}")
        time.sleep(1)


def ensure_record(run, x, y, entry, title):
    """x follows y and syncs until it holds y's record."""
    if x.has_entry(entry, title):
        return
    x.follow(y.key)
    got = sync_until(x, {y.name: (entry, title)}, time.time(), run.args.sync_timeout)
    if not got:
        raise Fail(f"{x.name} did not get {y.name}'s {title} within {run.args.sync_timeout} s")


def wait_job(x, jid, timeout, on_poll=None, every=0.5):
    end = time.time() + timeout
    while True:
        d = x.job(jid)
        if d["state"] == "done":
            return d
        if d["state"] in ("failed", "cancelled"):
            raise Fail(f"{x.name}: download {jid} {d['state']}: {d.get('error')}")
        if on_poll:
            on_poll(d)
        if time.time() > end:
            raise Fail(f"{x.name}: download {jid} not done after {timeout} s (state {d['state']}, "
                       f"{d.get('pieces_done')}/{d.get('pieces_total')} pieces)")
        time.sleep(every)


def progress(d):
    t, k = d.get("pieces_total") or 0, d.get("pieces_done") or 0
    return k / t if t else 0.0


def sources_of(run, d):
    return [{"node": run.nm(s["peer"]), "pieces": s["pieces"], "bytes": s.get("bytes", 0)}
            for s in d.get("sources") or [] if s.get("pieces")]


def path_delta(before, after, side):
    return {k: after[k][side] - before.get(k, {}).get(side, 0) for k in after}


def measure_download(run, x, version, watch=None, timeout=None):
    """x downloads a version (fetched again if an earlier run downloaded it): times, MB/s, sources and the paths
    used, from the change of reach.paths on every watched node."""
    timeout = timeout or run.args.dl_timeout
    watch = [n for n in (watch or run.active()) if n.peer_id]
    x.forget_version(version)
    before = dict(par_all(lambda n: (n.name, n.paths()), watch))
    t0 = time.time()
    j = x.szn("get", version, timeout=600)
    d = wait_job(x, j["id"], timeout)
    wall = time.time() - t0
    after = dict(par_all(lambda n: (n.name, n.paths()), watch))
    if d.get("output"):
        x.remember_output(version, d["output"])
    fetch_s = (d["fetched_ms"] - d["started_ms"]) / 1000 if d.get("fetched_ms") and d.get("started_ms") else wall
    got = sum(s.get("bytes", 0) for s in d.get("sources") or [])
    pin = path_delta(before[x.name], after[x.name], "bytes_in")
    pout = {}
    for n in watch:
        if n is not x:
            dd = {k: v for k, v in path_delta(before[n.name], after[n.name], "bytes_out").items() if v > 0}
            if dd:
                pout[n.name] = dd
    return {"downloader": x.name, "version": version, "job": j["id"], "state": d["state"],
            "bytes_total": d.get("bytes_total"), "bytes_from_peers": got, "fetch_s": round(fetch_s, 2),
            "wall_s": round(wall, 2), "mb_s": round(got / fetch_s / 1e6, 2) if fetch_s > 0 else None,
            "sources": sources_of(run, d), "resumed_pieces": d.get("resumed_pieces"),
            "paths_in": pin, "paths_out": pout, "path_used": sorted(k for k, v in pin.items() if v > 0)}


def dl_text(d):
    src = ", ".join(f"{s['node']} {s['pieces']} pieces/{mb(s['bytes'])}" for s in d["sources"]) or "no source"
    outs = "; ".join(f"{n} sent {', '.join(f'{k} {mb(v)}' for k, v in o.items())}" for n, o in d["paths_out"].items())
    return (f"{mb(d['bytes_from_peers'])} in {d['fetch_s']:.1f} s = {d['mb_s']} MB/s ({d['wall_s']:.1f} s wall); "
            f"sources: {src}; path in: {'+'.join(d['path_used']) or 'none seen'}" + (f" ({outs})" if outs else ""))


def connections(run, nodes):
    rows = []
    for n, peers, e in par(lambda n: n.peers(), nodes):
        if e:
            if isinstance(e, Dropped):
                raise e
            rows.append({"node": n.name, "error": str(e)})
            continue
        for p in peers:
            rows.append({"node": n.name, "peer": run.nm(p["peer"]), "known": p["peer"] in run.by_peer,
                         "paths": p["paths"], "addrs": p["addrs"], "relayed_only": p.get("relayed_only")})
    return rows


def conn_text(rows):
    known = [r for r in rows if r.get("known")]
    others = len([r for r in rows if "peer" in r and not r.get("known")])
    t = ", ".join(f"{r['node']}→{r['peer']} {'+'.join(sorted(set(r['paths'])))}" for r in known) or "none"
    return t + (f" (+{others} other peers)" if others else "")


def results_lines(res, fmt):
    """Lines for par() results: fmt(node, result) or the error; and whether all succeeded."""
    lines, ok = [], True
    for n, r, e in res:
        if isinstance(e, Dropped):
            lines.append(f"{n.name}: dropped (stop file)")
        elif e:
            ok = False
            lines.append(f"{n.name}: ERROR {e}")
        else:
            line, good = fmt(n, r)
            ok &= good
            lines.append(line)
    return lines, ok


def pick_pair(run, opt, cands, what):
    """(x, y) from an option X:Y, else the last candidate and another, on another site when there is one."""
    if opt:
        a, b = opt.split(":")
        x, y = run.node(a), run.node(b)
        for n in (x, y):
            if n not in run.active():
                raise Skip(f"{n.name} is not in the run")
            if n not in cands:
                raise Skip(f"{n.name} cannot take part in {what}")
        return x, y
    if len(cands) < 2:
        raise Skip(f"{what} needs two nodes with an album")
    x = cands[-1]
    others = [n for n in cands if n is not x]
    return x, next((n for n in others if n.site != x.site), others[0])


def verdict(ok):
    return "pass" if ok else "fail"


# ---------------------------------------------------------------------------------------------------------------
# Checks


def check_18(run):
    """Bootstrap: nodes given only the bootstrap node's address connect to it and get DHT routing peers."""
    boots = [n for n in run.active() if n.bootstrap]
    others = [n for n in run.active() if not n.bootstrap]
    if not boots or not others:
        raise Skip("needs a bootstrap node and another node")
    ids = {b.peer_id for b in boots}

    def one(n):
        m = n.st.get("boot_measure")
        if not n.boot_measure and m and m.get("fresh") and not m.get("reported"):
            n.boot_measure = dict(m)  # measured by an earlier --setup-only
            m["reported"] = True
            n.save_state()
        if not n.boot_measure:
            log(f"{n.name}: restarting it to time its bootstrap (it keeps its peer cache)")
            n.stop()
            n.start()
            n.boot_measure = n.measure_bootstrap(ids)
        return n.boot_measure

    def fmt(n, m):
        good = m["connect_s"] is not None and m["routing_s"] is not None
        how = "new node" if m["fresh"] else "restarted, peer cache kept"
        return (f"{n.name} ({how}): up {m['ready_s']} s, connected to the bootstrap node at "
                f"{m['connect_s'] if m['connect_s'] is not None else 'NEVER'} s, routing peers > 0 at "
                f"{m['routing_s'] if m['routing_s'] is not None else 'NEVER'} s ({m['routing_peers']} then)"), good

    res = par(one, others)
    lines, ok = results_lines(res, fmt)
    data = {"bootstrap": {b.name: boot_addrs(b) for b in boots},
            "nodes": {n.name: r for n, r, e in res if r}}
    return verdict(ok), "; ".join(lines), data


def autonat_text(tests):
    ok = sorted({t["addr"] for t in tests if t.get("reachable")})
    bad = [f"{t['addr']} ({(t.get('error') or 'unreachable')[:80]})" for t in tests if not t.get("reachable")][:3]
    return f"{len(tests)} AutoNAT tests, reachable: {ok or 'none'}" + (f", not: {bad}" if bad else "")


def check_19(run):
    """Reachability: each node's verdict reaches its `expect` within --reach-timeout."""
    nodes = [n for n in run.active() if n.expect]
    if not nodes:
        raise Skip("no node has an expected verdict (expect)")
    timeout = run.args.reach_timeout

    def one(n):
        t0 = time.time()
        while True:
            r = n.reach()
            if r["reachability"] == n.expect or time.time() - t0 > timeout:
                break
            time.sleep(2)
        since = time.time() - n.t_launch if n.t_launch else None
        return {"expect": n.expect, "got": r["reachability"], "waited_s": round(time.time() - t0, 1),
                "since_start_s": since and round(since, 1), "external_addrs": r["external_addrs"],
                "candidates": r["candidates"][:6], "kad_mode": r["kad_mode"], "autonat": r["autonat"][:10],
                "relay_server": r["relay_server"], "upnp": r["upnp"]}

    def fmt(n, r):
        good = r["got"] == r["expect"]
        return (f"{n.name}: {r['got']} (expected {r['expect']}, waited {r['waited_s']} s), kad {r['kad_mode']}, "
                f"external {r['external_addrs'] or 'none'}, {autonat_text(r['autonat'])}"), good

    res = par(one, nodes)
    lines, ok = results_lines(res, fmt)
    return verdict(ok), "; ".join(lines), {n.name: r for n, r, e in res if r}


def check_20(run):
    """Relay: nodes expected private hold a reserved relay on a node of the run that offers one."""
    nodes = [n for n in run.active() if n.expect_relay]
    if not nodes:
        raise Skip("no node is expected to need a relay (expect private, or expect_relay)")
    timeout = run.args.reach_timeout

    def one(n):
        t0 = time.time()
        while True:
            r = n.reach()
            res = [x for x in r["relays"] if x.get("reserved")]
            if res or time.time() - t0 > timeout:
                break
            time.sleep(2)
        out = {"waited_s": round(time.time() - t0, 1), "relays": r["relays"], "reachability": r["reachability"],
               "relay_nodes": []}
        for x in res:
            rn = run.by_peer.get(peer_of(x["relay"]))
            info = {"relay": run.nm(peer_of(x["relay"])), "addr": x["addr"]}
            if rn:
                rr = rn.reach()
                info.update(reservations=rr["relay_reservations"], circuits=rr["relay_circuits"],
                            relay_server=rr["relay_server"], reachability=rr["reachability"])
            out["relay_nodes"].append(info)
        return out

    def fmt(n, r):
        good = any(i.get("relay_server") for i in r["relay_nodes"])
        if not r["relay_nodes"]:
            return (f"{n.name} ({r['reachability']}): no reserved relay after {r['waited_s']} s "
                    f"(relays tried: {[run.nm(peer_of(x['relay'])) for x in r['relays']] or 'none'})"), False
        rel = ", ".join(f"{i['relay']} ({i.get('reachability', 'not a node of the run')}, "
                        f"{i.get('reservations', '?')} reservations, {i.get('circuits', '?')} circuits)"
                        for i in r["relay_nodes"])
        return f"{n.name} ({r['reachability']}): reserved on {rel}", good

    res = par(one, nodes)
    lines, ok = results_lines(res, fmt)
    return verdict(ok), "; ".join(lines), {n.name: r for n, r, e in res if r}


def check_21(run):
    """Feeds over the DHT: every node follows every other node's key and syncs until it finds their releases."""
    nodes = [n for n in run.active() if n.album.get("entry")]
    if len(nodes) < 2:
        raise Skip("needs two nodes with an album")
    pre = {}
    for x in nodes:
        for y in nodes:
            if x is not y and y.key in x.st.get("follows", []):
                pre[(x.name, y.name)] = True
    t0 = {}

    def follow_all(x):
        for y in nodes:
            if y is not x:
                x.follow(y.key)
        t0[x.name] = time.time()

    par_all(follow_all, nodes)

    def sync(x):
        want = {y.name: (y.album["entry"], y.album["title"]) for y in nodes if y is not x}
        return sync_until(x, want, t0[x.name], run.args.sync_timeout)

    res = par(sync, nodes)
    times, lines, ok = {}, [], True
    for x, got, e in res:
        if isinstance(e, Dropped):
            lines.append(f"{x.name}: dropped")
            continue
        if e:
            ok = False
            lines.append(f"{x.name}: ERROR {e}")
            continue
        for y in nodes:
            if y is x:
                continue
            s = got.get(y.name)
            times[f"{x.name}<-{y.name}"] = s
            if s is None and y.root.dropped:
                lines.append(f"{x.name}←{y.name} not found ({y.name} was dropped)")
                continue
            ok &= s is not None
            lines.append(f"{x.name}←{y.name} " + ("NOT FOUND" if s is None else
                                                  f"{s} s" + (" (followed in an earlier run)" if pre.get((x.name, y.name)) else "")))
    rows = connections(run, run.active())
    return verdict(ok), "; ".join(lines) + f"; connections after: {conn_text(rows)}", \
        {"seconds": times, "connections": rows, "timeout_s": run.args.sync_timeout}


def check_22(run):
    """Paths: the kinds of path of each connection between nodes; NATed nodes on different sites must be hole
    punched or relayed, never direct."""
    nodes = run.active()
    rows = connections(run, nodes)
    reach = dict(par_all(lambda n: (n.name, n.reach()), nodes))
    pairs = {}
    for r in rows:
        if r.get("known"):
            pairs.setdefault(tuple(sorted((r["node"], r["peer"]))), []).append(r)
    bad, judged, lines = [], 0, []
    for (a, b), rs in sorted(pairs.items()):
        na, nb = run.by_name.get(a) or run.lan_by_name(a), run.by_name.get(b) or run.lan_by_name(b)
        kinds = sorted({k for r in rs for k in r["paths"]})
        lines.append(f"{a}–{b}: {'+'.join(kinds)}")
        if na and nb and na.site != nb.site:
            for r in rs:
                for kind, addr in zip(r["paths"], r["addrs"]):
                    if kind == "direct" and is_private(addr):
                        bad.append(f"{r['node']}→{r['peer']} direct over the private address {addr}")
            if na.expect == "private" and nb.expect == "private":
                judged += 1
                if "direct" in kinds:
                    bad.append(f"{a}–{b} (both private, sites {na.site} and {nb.site}) has a direct path")
    holes = {n: {"ok": r["hole_punch_ok"], "failed": r["hole_punch_failed"], "errors": r["hole_punch_errors"][:3]}
             for n, r in reach.items()}
    hp = ", ".join(f"{n} {h['ok']} ok/{h['failed']} failed" for n, h in holes.items() if h["ok"] or h["failed"])
    summary = "; ".join(lines) + f"; hole punches: {hp or 'none'}"
    data = {"connections": rows, "hole_punch": holes, "problems": bad,
            "traffic": {n: r["paths"] for n, r in reach.items()}}
    if bad:
        return "fail", summary + f"; PROBLEMS: {bad}", data
    if not judged:
        return "skip", "no pair of NATed nodes (expect private) on different sites is connected; " + summary, data
    return "pass", f"{judged} NATed pairs hole punched or relayed; " + summary, data


def check_23(run):
    """Downloads: a ring (each node downloads the next node's album), plus both ways for --both-ways pairs."""
    nodes = [n for n in run.active() if n.album.get("version")]
    if len(nodes) < 2:
        raise Skip("needs two nodes with an album")
    pairs = [(nodes[i], nodes[(i + 1) % len(nodes)]) for i in range(len(nodes))]
    for p in filter(None, (run.args.both_ways or "").split(",")):
        a, b = (run.node(x) for x in p.split(":"))
        for x, y in ((a, b), (b, a)):
            if (x, y) not in pairs and x in nodes and y in nodes:
                pairs.append((x, y))
    out, lines, ok = [], [], True
    for x, y in pairs:
        try:
            ensure_record(run, x, y, y.album["entry"], y.album["title"])
            d = measure_download(run, x, y.album["version"])
            d["owner"] = y.name
            out.append(d)
            lines.append(f"{x.name}←{y.name}: {dl_text(d)}")
        except Dropped as e:
            lines.append(f"{x.name}←{y.name}: skipped, node {e} was dropped")
            out.append({"downloader": x.name, "owner": y.name, "skipped": f"{e} dropped"})
        except Fail as e:
            ok = False
            lines.append(f"{x.name}←{y.name}: FAILED {e}")
            out.append({"downloader": x.name, "owner": y.name, "error": str(e)})
    return verdict(ok), "; ".join(lines), {"downloads": out}


def igd_src():
    return (HERE / "igd.py").read_text()


def check_24(run):
    """TOC lookup: x writes the same album as y (same seed) outside its library and runs szn whois on a track."""
    cands = [n for n in run.active() if n.album_spec]
    x, y = pick_pair(run, run.args.toc_pair, cands, "the TOC lookup")
    a = run.run_cfg["toc_album"]
    k = y.st.get("toc_runs", 0) + 1
    seed = TOC_SEED_BASE + y.album_spec["seed"] * 100 + k % 100
    # A second identity of y that nobody follows: its records reach x only through the lookup, on every run.
    if not y.st.get("toc_identity"):
        v = y.szn("identity", "new", "--root-key-out", f"{y.home}/toc-root.key", "--label", "nettest toc")
        y.st["toc_identity"] = v["key"]
        y.save_state()
    name = f"nt-toc-{y.name}-s{seed}"
    path = y.make_rip(f"{y.home}/toc", name, seed, a["tracks"], a["seconds"])
    ann0 = (y.status()["net"].get("announce") or {}).get("provided", 0)
    s = y.import_rip(path, "--no-share", "--as", y.st["toc_identity"])
    y.st["toc_runs"] = k
    y.save_state()

    def announced():
        a = y.status()["net"].get("announce") or {}
        return a.get("provided", 0) > ann0 and not a.get("in_flight")

    try:
        wait_for(f"{y.name} to announce", announced, 90, every=1.0)
        ann = "announced"
    except Fail:
        ann = "not seen announced within 90 s"
    xd = x.make_rip(f"{x.home}/scratch/toc", name, seed, a["tracks"], a["seconds"])
    track = x.must(f"ls {q(xd)}/*.flac | head -n 1", 30).strip()
    connected = y.peer_id in {p["peer"] for p in x.peers()}
    t0 = time.time()
    w = x.szn("whois", track, timeout=600)
    dt = time.time() - t0
    recs = [r for t in w.get("tracks") or [] for r in t.get("records") or []]
    found = [r for r in recs if r.get("entry") == s["entry"]]
    lk = w.get("lookups") or {}
    steps = lk.get("steps") or []
    via = sorted({st["via"] for st in steps if st.get("stored") or st.get("entries")})
    asked = [f"{st.get('via')} {run.nm(st.get('peer'))}: {st.get('entries', 0)} entries"
             + (f" ({st['error'][:60]})" if st.get("error") else "") for st in steps]
    summary = (f"{x.name} ran whois on a copy of {y.name}'s album (seed {seed}, record by a second identity of "
               f"{y.name}, {ann}; {x.name} {'was' if connected else 'was not'} connected to {y.name}): "
               f"{len(found)} of {len(recs)} records are {y.name}'s, found via {via or 'nothing'} in {dt:.1f} s; "
               f"asked: {asked or 'nobody'}; unknown tracks before/after {lk.get('unknown_before')}/"
               f"{lk.get('unknown_after')}")
    return verdict(bool(found)), summary, {"x": x.name, "y": y.name, "seed": seed, "entry": s["entry"],
                                           "connected_before": connected, "whois": w, "seconds": round(dt, 2)}


def check_25(run):
    """Resume: x downloads from y; x is killed (-9) mid-download and restarted; then y is stopped and restarted
    mid-download. y uploads at resume_rate meanwhile, with albums only y holds."""
    cands = [n for n in run.active() if n.album_spec]
    x, y = pick_pair(run, run.args.resume_pair, cands, "the resume check")
    a, rate, pause = run.run_cfg["resume_album"], run.run_cfg["resume_rate"], run.run_cfg["resume_pause"]
    k = y.st.get("resume_runs", 0) + 1
    rels = []
    for part in (0, 1):
        seed = RESUME_SEED_BASE + y.album_spec["seed"] * 100 + (k * 2 + part) % 100
        path = y.make_rip(f"{y.home}/resume", f"nt-res-{y.name}-s{seed}", seed, a["tracks"], a["seconds"])
        s = y.import_rip(path, "--share")
        rels.append({"entry": s["entry"], "version": s["version"], "title": f"Synthetic Album {seed}"})
    y.st["resume_runs"] = k
    y.save_state()
    for r in rels:
        ensure_record(run, x, y, r["entry"], r["title"])
    log(f"{y.name}: restarting with upload_rate {rate} B/s")
    y.restart(upload_rate=rate)
    data, parts = {"x": x.name, "y": y.name, "upload_rate": rate}, []
    try:
        # Part 1: kill -9 of the downloader.
        t0 = time.time()
        jid = x.szn("get", rels[0]["version"], timeout=600)["id"]
        d = wait_for(f"{x.name}'s download to reach 30 %",
                     lambda: (lambda d: d if d["state"] != "running" or progress(d) >= 0.3 else None)(x.job(jid)),
                     run.args.dl_timeout, every=0.25)
        if d["state"] != "running":
            raise Fail(f"the first download was {d['state']} before 30 % could be seen; lower resume_rate")
        at, total = d["pieces_done"], d["pieces_total"]
        pid = x.kill9()
        log(f"{x.name}: daemon {pid} killed at {at}/{total} pieces ({at / total:.0%})")
        x.start()
        d = wait_job(x, jid, run.args.dl_timeout)
        after = sum(s["pieces"] for s in d.get("sources") or [])
        resumed = d.get("resumed_pieces") or 0
        ok1 = d["state"] == "done" and resumed > 0 and resumed + after <= total
        parts.append(("downloader killed", ok1,
                      f"killed at {at}/{total} pieces ({at / total:.0%}); after the restart {resumed} pieces resumed, "
                      f"{after} fetched; done in {time.time() - t0:.1f} s"))
        data["kill"] = {"at": at, "total": total, "resumed": resumed, "fetched_after": after,
                        "seconds": round(time.time() - t0, 1), "sources": sources_of(run, d)}
        if d.get("output"):
            x.remember_output(rels[0]["version"], d["output"])

        # Part 2: the source stops and comes back.
        t0 = time.time()
        jid = x.szn("get", rels[1]["version"], timeout=600)["id"]
        d = wait_for(f"{x.name}'s download to reach 30 %",
                     lambda: (lambda d: d if d["state"] != "running" or progress(d) >= 0.3 else None)(x.job(jid)),
                     run.args.dl_timeout, every=0.25)
        if d["state"] != "running":
            raise Fail(f"the second download was {d['state']} before 30 % could be seen; lower resume_rate")
        at, total = d["pieces_done"], d["pieces_total"]
        how = y.stop()
        t_stop = time.time()
        log(f"{y.name}: stopped ({how}) while {x.name} was at {at}/{total} pieces; waiting {pause} s")
        seen = [at]
        end = time.time() + pause
        while time.time() < end:
            dd = x.job(jid)
            if dd["state"] in ("failed", "cancelled", "done"):
                break
            seen.append(dd.get("pieces_done") or 0)
            time.sleep(1)
        state_while = x.job(jid)["state"]
        y.start()
        t_back = time.time()
        first = {}

        def moved(dd):
            if "s" not in first and (dd.get("pieces_done") or 0) > max(seen):
                first["s"] = time.time() - t_back

        d = wait_job(x, jid, run.args.dl_timeout, on_poll=moved)
        resume_s = first.get("s")
        ok2 = d["state"] == "done" and state_while == "running"
        parts.append(("source stopped", ok2,
                      f"{y.name} stopped at {at}/{total} pieces ({at / total:.0%}) for {t_back - t_stop:.0f} s, "
                      f"{x.name} reached {max(seen)} meanwhile and stayed {state_while}; progress again "
                      f"{'%.1f s' % resume_s if resume_s is not None else '(not seen before the end)'} after "
                      f"{y.name} was back; done in {time.time() - t0:.1f} s"))
        data["source_stop"] = {"at": at, "total": total, "during_pause": max(seen), "state_during": state_while,
                               "resume_s": resume_s and round(resume_s, 1), "seconds": round(time.time() - t0, 1),
                               "sources": sources_of(run, d)}
        if d.get("output"):
            x.remember_output(rels[1]["version"], d["output"])
    finally:
        try:
            if y.st.get("config"):
                log(f"{y.name}: restarting with its own settings")
                y.restart()
        except Dropped:
            pass
    ok = len(parts) == 2 and all(p[1] for p in parts)
    return verdict(ok), "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts), data


def check_26(run):
    """LAN: instances with no bootstrap and mDNS on find each other, follow and sync both ways, download both
    ways, and a third instance downloads from two sources."""
    inst = [i for i in run.lan_nodes() if not i.root.dropped and not i.root.broken]
    if len(inst) < 2:
        raise Skip('needs two LAN instances or more ("lan": N on nodes of one LAN)')
    parents = list(dict.fromkeys(i.parent for i in inst))
    for i in inst:
        i.resolve()
    parts, data = [], {"instances": [i.name for i in inst]}
    try:
        par_all(lambda i: (i.stop(grace=10), i.wipe()), inst)
        holders = {}
        for p in parents:
            if p.spec["lan_netns"]:
                h = holders.get(p.host.key)
                if not h:
                    h = holders[p.host.key] = p
                    log(f"{p.host.name}: LAN instances in a private network namespace (holder PID {p.start_netns()})")
                p.netns = h.netns
        for i in inst:
            if i.parent.netns:
                i.resolved = False
                i.resolve()
        par_all(lambda i: i.prepare(), inst)
        par_all(lambda i: i.ensure_running([]), inst)
        ids = {i.peer_id: i for i in inst}

        def find(i):
            want = set(ids) - {i.peer_id}
            seen = {}
            end = i.t_launch + 120
            while len(seen) < len(want) and time.time() < end:
                for p in i.peers():
                    if p["peer"] in want and p["peer"] not in seen:
                        seen[p["peer"]] = {"s": round(time.time() - i.t_launch, 1), "paths": p["paths"],
                                           "addrs": p["addrs"]}
                time.sleep(0.5)
            return seen

        res = par(find, inst)
        found = {i.name: {ids[p].name: v for p, v in r.items()} for i, r, e in res if r is not None}
        ok = all(len(f) == len(inst) - 1 for f in found.values()) and len(found) == len(inst)
        parts.append(("found each other", ok, ", ".join(
            f"{a}→{b} {v['s']} s ({'+'.join(sorted(set(v['paths'])))} {v['addrs'][0] if v['addrs'] else ''})"
            for a, f in found.items() for b, v in f.items()) or "nothing"))
        data["discovery"] = found
        if not ok:
            raise Fail("; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts))
        par_all(lambda i: i.ensure_album(), inst)

        t0 = {}

        def fol(i):
            for j in inst:
                if j is not i:
                    i.follow(j.key)
            t0[i.name] = time.time()

        par_all(fol, inst)
        res = par(lambda i: sync_until(i, {j.name: (j.album["entry"], j.album["title"]) for j in inst if j is not i},
                                       t0[i.name], run.args.sync_timeout), inst)
        synced = {i.name: r for i, r, e in res if r is not None}
        ok = all(len(r) == len(inst) - 1 for r in synced.values()) and len(synced) == len(inst)
        parts.append(("follow and sync", ok, ", ".join(f"{a}←{b} {s} s" for a, r in synced.items()
                                                        for b, s in r.items()) or "nothing"))
        data["sync"] = synced
        if not ok:
            raise Fail("; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts))

        l1, l2 = inst[0], inst[1]
        data["downloads"] = []
        for x, y in ((l2, l1), (l1, l2)):
            d = measure_download(run, x, y.album["version"], watch=inst)
            d["owner"] = y.name
            data["downloads"].append(d)
            parts.append((f"{x.name}←{y.name}", d["state"] == "done", dl_text(d)))
        if len(inst) >= 3:
            l3 = inst[2]
            d = measure_download(run, l3, l1.album["version"], watch=inst)
            d["owner"] = l1.name
            data["swarm"] = d
            n_src = len(d["sources"])
            parts.append((f"swarm {l3.name}←{l1.name}+{l2.name}", d["state"] == "done" and n_src >= 2,
                          f"{n_src} sources; " + dl_text(d)))
        else:
            parts.append(("swarm", True, "skipped: needs a third instance"))
    finally:
        for i, how, e in par(lambda i: i.stop(grace=20), inst):
            if e and not isinstance(e, Dropped):
                log(f"{i.name}: stopping: {e}")
        for p in parents:
            try:
                p.kill_extras(unchecked=True)
            except Fail as e:
                log(f"{p.name}: {e}")
        run.collect_logs(inst)
        if not run.args.keep:
            for i, _, e in par(lambda i: i.wipe(), inst):
                if e and not isinstance(e, Dropped):
                    log(f"{i.name}: cleaning: {e}")
    ok = all(p[1] for p in parts)
    return verdict(ok), "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts), data


def igd_list(n):
    """The UPnP gateways seen from n's host, with their mappings (igd.py run there)."""
    script = (f"cd {q(n.home)} && {n.prefix()} python3 -I - list --timeout 3 <<'NETTEST_IGD_PY'\n"
              f"{igd_src()}\nNETTEST_IGD_PY")
    out = n.must(script, 120, "igd.py list")
    return json.loads(out)["gateways"]


def mappings_of(gws, locals_):
    """The mappings in gws that point at one of the node's local (ip, port, proto)."""
    out = []
    for g in gws:
        for s in g.get("services", []):
            for m in s.get("mappings") or []:
                if (m.get("internal_client"), m.get("internal_port"), m.get("protocol")) in locals_:
                    out.append(m)
    return out


def check_27(run):
    """UPnP: a node with upnp on gets a mapping, is reachable at its external address, and removes the mapping
    when it stops."""
    want = run.args.upnp_node
    nodes = [n for n in run.active() if (n.name == want if want else n.spec["config"].get("upnp"))]
    if not nodes:
        raise Skip("no node has upnp on (config upnp: true, or --upnp-node)")
    u = nodes[0]
    if run.args.upnp_peer:
        peer = run.node(run.args.upnp_peer)
    else:
        peer = next((n for n in run.active() if n is not u and n.site != u.site), None)
    gws = igd_list(u)
    if not gws:
        raise Skip(f"no UPnP gateway answered SSDP on {u.name}'s network")
    data = {"node": u.name, "peer": peer and peer.name, "gateways": [g["location"] for g in gws]}
    parts = []
    u.stop()
    before = igd_list(u)
    try:
        cfg = dict(u.st["config"], upnp=True)
        u.apply_config(cfg)
        u.start()

        def mapped():
            r = u.reach()
            return r if r["upnp"] in ("no gateway", "gateway not public") or r["upnp_mapped"] else None

        try:
            r = wait_for(f"{u.name} to map a port", mapped, 120, every=2)
        except Fail:
            r = u.reach()
        data["reach"] = {"upnp": r["upnp"], "upnp_mapped": r["upnp_mapped"], "external_addrs": r["external_addrs"]}
        locs = {ip_port_proto(m[0]) for m in r["upnp_mapped"]} - {None}
        running = igd_list(u)
        ours = mappings_of(running, locs)
        parts.append(("mapped", r["upnp"] == "mapped" and bool(ours),
                      f"reach.upnp {r['upnp']}, {r['upnp_mapped']}; the router lists {len(ours)} mappings to it"))
        if peer:
            ok_any, tried = False, []
            for local, ext in r["upnp_mapped"]:
                if "/tcp/" not in ext:
                    continue
                addr = f"{ext}/p2p/{u.peer_id}"
                rc, out, err = peer.szn_raw("peers", "connect", addr, timeout=90)
                tried.append(f"{addr}: {'ok' if rc == 0 else tail(err, 120)}")
                ok_any |= rc == 0
            parts.append((f"{peer.name} connects", ok_any, "; ".join(tried) or "no TCP mapping"))
        else:
            parts.append(("connect", True, "skipped: no node on another site (--upnp-peer)"))
        u.stop()
        after = igd_list(u)
        left = mappings_of(after, locs)
        parts.append(("gone after stop", not left, f"{len(mappings_of(before, locs))} mappings before the start, "
                      f"{len(ours)} while running, {len(left)} after the stop"))
        data.update(before=mappings_of(before, locs), running=ours, after=left)
    finally:
        try:
            u.apply_config(u.st["config"])
            u.start()
        except Dropped:
            pass
    ok = all(p[1] for p in parts)
    return verdict(ok), "; ".join(f"{p[0]}: {'ok' if p[1] else 'FAILED'} ({p[2]})" for p in parts), data


TCP_PROG = r'''
# nettest-tcp: a raw TCP transfer (receiver: recv LISTEN OUT WAIT; sender: send HOST PORT MB)
import json, socket, sys, time
if sys.argv[1] == "recv":
    host, port = sys.argv[2].rsplit(":", 1)
    host = host.strip("[]")
    out, wait = sys.argv[3], float(sys.argv[4])
    s = socket.socket(socket.AF_INET6 if ":" in host else socket.AF_INET)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind((host, int(port)))
    s.listen(1)
    s.settimeout(wait)
    with open(out + ".port", "w") as f:
        f.write(str(s.getsockname()[1]))
    try:
        c, peer = s.accept()
    except OSError as e:
        json.dump({"error": f"no connection: {e}"}, open(out, "w"))
        sys.exit(1)
    c.settimeout(120)
    n, t0, buf = 0, None, bytearray(1 << 20)
    while True:
        k = c.recv_into(buf)
        if not k:
            break
        if t0 is None:
            t0 = time.time()
        n += k
    secs = time.time() - t0 if t0 else 0.0
    c.close()
    json.dump({"bytes": n, "secs": secs, "peer": peer[0]}, open(out, "w"))
else:
    host, port, mb = sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
    c = socket.create_connection((host, port), timeout=30)
    block = bytes(1 << 20)
    t0 = time.time()
    for _ in range(mb):
        c.sendall(block)
    c.shutdown(socket.SHUT_WR)
    c.recv(1)
    c.close()
    print(json.dumps({"bytes": mb << 20, "secs": time.time() - t0}))
'''


def tcp_test(run, x, y, size_mb):
    """x sends size_mb MiB to y over a plain TCP connection: MB/s as y received them."""
    listen = y.spec["tcp"].get("listen", "0.0.0.0:0")
    out = f"{y.home}/scratch/tcp-{int(time.time() * 1000)}.json"
    pid = int(y.must(f"cd {q(y.home)} || exit 1\nnohup {y.prefix()} python3 -I -c {q(TCP_PROG)} recv {q(listen)} {q(out)} "
                     f"60 > /dev/null 2>&1 < /dev/null &\necho $!", 60, "starting the TCP receiver").split()[-1])
    y.extra_pids.append((pid, "nettest-tcp"))
    try:
        port = int(wait_for(f"{y.name}'s TCP receiver", lambda: y.sh(f"cat {q(out)}.port 2>/dev/null", 30)[1].strip(),
                            30, every=0.5))
        given = y.spec["tcp"].get("addr")
        if given:
            host, p = given.rsplit(":", 1)
            host, port = host.strip("[]"), int(p)
        elif x.host is y.host:
            host = "127.0.0.1"
        elif not y.host.local:
            host = y.host.dest()
        else:
            raise Skip(f"how {x.name} reaches {y.name} is unknown: give {y.name} a tcp.addr")
        s = json.loads(x.must(x.cmd(["python3", "-I", "-c", TCP_PROG, "send", host, port, size_mb]),
                              size_mb * 2 + 120, f"sending {size_mb} MiB to {host}:{port}"))
        r = json.loads(wait_for(f"{y.name}'s TCP result", lambda: y.sh(f"cat {q(out)} 2>/dev/null", 30)[1].strip(),
                                60, every=0.5))
    finally:
        y.kill_extras()
        y.sh(f"rm -f {q(out)} {q(out)}.port", 30)
    if r.get("error"):
        raise Fail(f"{y.name}: {r['error']}")
    return {"from": x.name, "to": y.name, "addr": f"{host}:{port}", "bytes": r["bytes"], "secs": round(r["secs"], 2),
            "mb_s": round(r["bytes"] / r["secs"] / 1e6, 1) if r["secs"] else None, "sender_secs": round(s["secs"], 2)}


def check_28(run):
    """Raw TCP throughput between nodes that reach each other directly, to compare with checks 23 and 26."""
    pairs = [p for p in (run.args.throughput or "").split(",") if p]
    if not pairs:
        raise Skip("no pair given (--throughput X:Y)")
    size = run.args.throughput_mb or run.run_cfg["throughput_mb"]
    out, lines, ok = [], [], True
    for p in pairs:
        x, y = (run.node(n) for n in p.split(":"))
        try:
            r = tcp_test(run, x, y, size)
            out.append(r)
            lines.append(f"{x.name}→{y.name} ({r['addr']}): {mb(r['bytes'])} in {r['secs']} s = {r['mb_s']} MB/s")
        except Dropped:
            raise
        except (Fail, Skip) as e:
            ok = False
            lines.append(f"{x.name}→{y.name}: FAILED {e}")
    return verdict(ok), "; ".join(lines), {"transfers": out}


CHECKS = {18: check_18, 19: check_19, 20: check_20, 21: check_21, 22: check_22, 23: check_23, 24: check_24,
          25: check_25, 26: check_26, 27: check_27, 28: check_28}


def run_check(run, n):
    run.check_stops()
    t = time.time()
    log(f"check {n} ({NAMES[n]}): {CHECKS[n].__doc__.split(':')[0] if CHECKS[n].__doc__ else ''}")
    try:
        status, summary, data = CHECKS[n](run)
    except Skip as e:
        status, summary, data = "skip", str(e), {}
    except Dropped as e:
        status, summary, data = "skip", f"node {e} was dropped during the check (stop file)", {}
    except Fail as e:
        status, summary, data = "fail", str(e), {}
    except KeyboardInterrupt:
        run.record(n, "error", "interrupted", {}, time.time() - t)
        raise
    except Exception as e:
        traceback.print_exc()
        status, summary, data = "error", f"{type(e).__name__}: {e}", {"traceback": traceback.format_exc()}
    run.record(n, status, summary, data, time.time() - t)


def parse_checks(text):
    out = set()
    for part in text.split(","):
        part = part.strip()
        if not part:
            continue
        a, _, b = part.partition("-")
        out |= set(range(int(a), int(b or a) + 1))
    bad = out - set(CHECKS)
    if bad:
        raise argparse.ArgumentTypeError(f"no checks {sorted(bad)} (18 to 28)")
    return out


def main(argv=None):
    global _LOGF
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("hosts", help="the hosts file (JSON)")
    ap.add_argument("--out", default="nettest-out", help="where run folders go (default: ./nettest-out)")
    ap.add_argument("--checks", type=parse_checks, help="e.g. 18,20-23 (default: 18 to 27, and 28 with --throughput)")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--setup-only", action="store_true", help="set the nodes up and leave them running")
    mode.add_argument("--teardown", action="store_true", help="stop the nodes (and with --clean delete their folders)")
    ap.add_argument("--keep", action="store_true", help="leave the nodes running after the checks")
    ap.add_argument("--clean", action="store_true", help="delete each node's home and data folders at the end")
    ap.add_argument("--fresh", action="store_true", help="delete each node's folders first: new identities")
    ap.add_argument("--both-ways", metavar="X:Y,...", help="check 23: also download both ways between these")
    ap.add_argument("--resume-pair", metavar="X:Y", help="check 25: X downloads from Y")
    ap.add_argument("--toc-pair", metavar="X:Y", help="check 24: X looks up a copy of Y's album")
    ap.add_argument("--upnp-node", help="check 27: the node to run with upnp on (default: those with upnp on)")
    ap.add_argument("--upnp-peer", help="check 27: the node that connects to the mapped address")
    ap.add_argument("--throughput", metavar="X:Y,...", help="check 28: X sends to Y over plain TCP")
    ap.add_argument("--throughput-mb", type=int, help="check 28: MiB per transfer (default: throughput_mb, 100)")
    ap.add_argument("--reach-timeout", type=float, default=180, help="checks 19 and 20 (s)")
    ap.add_argument("--sync-timeout", type=float, default=300, help="finding a followed node's records (s)")
    ap.add_argument("--dl-timeout", type=float, default=900, help="one download (s)")
    args = ap.parse_args(argv)
    if args.keep and args.clean:
        ap.error("--keep and --clean contradict each other")
    specs, run_cfg = load_hosts(args.hosts)
    run = Run(args, specs, run_cfg)
    for opt in (args.resume_pair, args.toc_pair):
        if opt:
            for name in opt.split(":"):
                run.node(name)
    for opt in (args.both_ways, args.throughput):
        for p in filter(None, (opt or "").split(",")):
            if len(p.split(":")) != 2:
                ap.error(f"{p}: pairs are X:Y")
            for name in p.split(":"):
                run.node(name)
    _LOGF = open(run.dir / "nettest.log", "a")
    shutil.copyfile(args.hosts, run.dir / "hosts.json")
    log(f"run folder {run.dir}")

    def on_term(sig, _):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, on_term)
    crashed = None
    try:
        run.start()
        if args.teardown:
            teardown(run, args.clean)
        else:
            setup(run)
            if not args.setup_only:
                checks = args.checks or DEFAULT_CHECKS | ({28} if args.throughput else set())
                for n in ORDER:
                    if n in checks:
                        run_check(run, n)
    except KeyboardInterrupt:
        crashed = "interrupted"
        log("interrupted")
    except (Fail, Dropped) as e:
        crashed = str(e)
        log(f"the run stopped: {e}")
    except Exception as e:
        crashed = f"{type(e).__name__}: {e}"
        traceback.print_exc()
    finally:
        if not args.teardown:
            if args.keep or args.setup_only:
                for n in run.nodes:
                    if n.extra_pids:
                        try:
                            n.kill_extras(unchecked=True)
                        except Exception as e:
                            log(f"{n.name}: {e}")
                run.collect_logs([n for n in run.nodes if n.resolved])
                log("the nodes are left running (--teardown stops them)")
            else:
                try:
                    teardown(run, args.clean)
                except Exception as e:
                    log(f"teardown: {e}")
        run.done = True
        run.write_results()
        for h in run.hosts.values():
            try:
                h.close()
            except Exception:
                pass
        try:
            run.ctl.rmdir()  # only when empty
        except OSError:
            pass
    print()
    print(run.summary(), end="")
    print(f"results: {run.dir / 'results.json'}")
    if crashed:
        print(f"the run stopped early: {crashed}")
    bad = [r for r in run.results.values() if r["status"] in ("fail", "error")] or [n for n in run.nodes if n.broken]
    return 1 if bad or crashed else 0


if __name__ == "__main__":
    sys.exit(main())
