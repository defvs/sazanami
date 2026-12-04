#!/usr/bin/env python3
"""Runs a built package's programs once, on the system it was built for (build.yml runs it after packaging): `szn`
makes a throwaway node; the desktop app starts offscreen in control mode (see crates/szn-app/qml/Driver.qml) on that
node's data folder; its Start button starts the node's daemon; the app connects and shows its first page; it quits,
and the daemon it started stops with it.

    python3 -I tools/smoke/smoke.py --app <sazanami, or the AppImage> --szn <szn> --scratch <new folder>
                                    [--portable [--fat]] [--appimage]

--portable: the app is a portable install (a file named `portable` beside it): the node, the app's settings and the
root key file must stay in its folder, and nothing goes to the user's profile. --fat: that folder is on a FAT or
exFAT drive, which keeps no permissions: the node must take its key files as they are and say so in one line of
daemon.log, and the app must say nothing about it (SPEC §10, private files); without --fat, no such line.
--appimage: the app is an AppImage; the node must run a copy of szn in its data folder, not the one inside the image.

Only the standard library, so that it runs with any Python 3.9 or later.
"""

import argparse
import json
import os
import queue
import shutil
import stat
import subprocess
import sys
import threading
import time
from pathlib import Path


class Fail(Exception):
    pass


# What the daemon says in its log when it takes key files as they are on a FAT or exFAT drive.
OPEN_DRIVE = "readable by anyone with the drive"


def run(cmd, timeout=60):
    return subprocess.run([str(c) for c in cmd], capture_output=True, encoding="utf-8", errors="replace",
                          timeout=timeout, stdin=subprocess.DEVNULL)


def szn(binary, data, *args):
    """`szn --json [--data-dir data] …`: its JSON answer."""
    r = run([binary, "--json"] + (["--data-dir", data] if data else []) + list(args))
    if r.returncode != 0:
        raise Fail(f"szn {' '.join(map(str, args))}: exit {r.returncode}: {r.stderr.strip()[-500:]}")
    return json.loads(r.stdout) if r.stdout.strip() else None


class App:
    """The app in control mode: one JSON command per line on stdin, one answer per line on stdout."""

    def __init__(self, binary, data_dir):
        env = dict(os.environ, QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software", QT_FORCE_STDERR_LOGGING="1")
        for k in ("SZN_DATA_DIR", "SZN_CONFIG"):
            env.pop(k, None)
        args = [str(binary), "--control"] + (["--data-dir", str(data_dir)] if data_dir else [])
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.seq = 0
        ready = self._line(120)
        if not ready.get("ready"):
            raise Fail(f"the app's first line: {ready}")

    def _read(self):
        for line in self.p.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def _line(self, timeout):
        try:
            line = self.lines.get(timeout=timeout)
        except queue.Empty:
            raise Fail("the app did not answer") from None
        if line is None:
            raise Fail(f"the app exited ({self.p.wait()})")
        return json.loads(line)

    def cmd(self, c, timeout=60):
        self.seq += 1
        self.p.stdin.write((json.dumps(dict(c, id=self.seq)) + "\n").encode())
        self.p.stdin.flush()
        while True:
            a = self._line(timeout)
            if a.get("id") == self.seq:
                break
        if not a.get("ok"):
            raise Fail(f"{c}: {a.get('error')}")
        return a.get("value")

    def wait(self, what, js, timeout=120):
        end = time.time() + timeout
        while time.time() < end:
            if self.cmd({"cmd": "eval", "js": js}):
                return
            time.sleep(0.25)
        raise Fail(f"timed out waiting for {what}; the app shows: {self.cmd({'cmd': 'texts'})}")


def profile_dirs():
    """Where a node and the app keep their files by default on this system (a portable run must not make them)."""
    home = Path.home()
    if os.name == "nt":
        return [Path(os.environ["LOCALAPPDATA"]) / "sazanami", Path(os.environ["APPDATA"]) / "sazanami"]
    if sys.platform == "darwin":
        return [home / "Library/Application Support/sazanami", home / "Library/Caches/sazanami"]
    return [Path(os.environ.get("XDG_DATA_HOME") or home / ".local/share") / "sazanami",
            Path(os.environ.get("XDG_CONFIG_HOME") or home / ".config") / "sazanami",
            Path(os.environ.get("XDG_CACHE_HOME") or home / ".cache") / "sazanami"]


def main():
    # The programs write UTF-8; so does this script, whatever the system's code page (Windows).
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    a = argparse.ArgumentParser()
    a.add_argument("--app", required=True, type=Path)
    a.add_argument("--szn", required=True, type=Path)
    a.add_argument("--scratch", required=True, type=Path)
    a.add_argument("--portable", action="store_true")
    a.add_argument("--fat", action="store_true")
    a.add_argument("--appimage", action="store_true")
    o = a.parse_args()
    if o.fat and not o.portable:
        a.error("--fat is for a portable install")
    app_bin, szn_bin, scratch = o.app.resolve(), o.szn.resolve(), o.scratch.resolve()
    scratch.mkdir(parents=True)
    before = {d: d.exists() for d in profile_dirs()}

    # A portable install keeps its node in `data` beside the programs, and needs no --data-dir; otherwise the node
    # goes in the scratch folder.
    node = app_bin.parent / "data" if o.portable else scratch / "node"
    given = None if o.portable else node
    node.mkdir(parents=True)
    # Local addresses only, nothing announced on the network; the download folder in the scratch folder, under a
    # name that is not ASCII.
    downloads = scratch / "Téléchargements 音楽"
    conf = {
        "api_listen": "127.0.0.1:0", "p2p_listen": ["/ip4/127.0.0.1/tcp/0"], "bootstrap": [], "mdns": False,
        "upnp": False, "relay_server": False, "accuraterip": False, "download_dir": str(downloads),
    }
    (node / "config.toml").write_text("".join(f"{k} = {json.dumps(v)}\n" for k, v in conf.items()), encoding="utf-8")

    print("szn --version:", run([szn_bin, "--version"]).stdout.strip())
    # A throwaway identity, made for this run only; its words are not printed. A portable install writes the root
    # key file beside the programs by default.
    root_key = app_bin.parent / "sazanami-root.key" if o.portable else scratch / "root.key"
    made = szn(szn_bin, given, "init", *([] if o.portable else ["--root-key-out", root_key]))
    if Path(made["data_dir"]).resolve() != node.resolve():
        raise Fail(f"the node was made in {made['data_dir']}, not {node}")
    if not root_key.is_file():
        raise Fail(f"no root key file at {root_key} (szn says {made.get('root_key_file')})")
    print("node made in", node)
    if o.fat and os.name != "nt":
        # The drive must not keep modes, or this run would not show that the node takes key files as they are.
        modes = {k.name: oct(stat.S_IMODE(k.stat().st_mode)) for k in (node / "identities").glob("*.key")}
        print("device key modes:", modes)
        if not modes or all(int(m, 8) & 0o077 == 0 for m in modes.values()):
            raise Fail("the drive keeps file modes: this run tests no FAT drive")

    app = None
    try:
        app = App(app_bin, given)
        print("the app is ready")
        app.wait("the Start button", "return !!d.find('start');")
        app.cmd({"cmd": "click", "name": "start"})
        app.wait("the connection", "return App.inflight === 0 && App.ready && !!d.find('shell');")
        texts = app.cmd({"cmd": "texts"})
        print("connected; the app shows:", " | ".join(texts[:25]))
        said = [t for t in texts if "FAT" in t or "readable by" in t]
        if said:
            raise Fail(f"the app talks about the drive: {said}")
        st = szn(szn_bin, given, "status")
        print("daemon:", {k: st.get(k) for k in ("fp", "data_dir", "download_dir", "library_folders")})
        if Path(st["download_dir"]).resolve() != downloads.resolve() or not downloads.is_dir():
            raise Fail(f"the download folder is {st['download_dir']}, not {downloads}")
        if st["library_folders"] != 1:
            raise Fail("the download folder is not a library folder")
        if o.appimage:
            copy = node / "bin" / "szn"
            if not copy.is_file():
                raise Fail(f"no copy of szn at {copy}: the node runs from inside the AppImage")
            if copy.read_bytes() != szn_bin.read_bytes():
                raise Fail(f"{copy} is not the szn built ({szn_bin})")
            print("the node runs", copy, "--", run([copy, "--version"]).stdout.strip())
        app.cmd({"cmd": "quit"})
        code = app.p.wait(timeout=60)
        if code != 0:
            raise Fail(f"the app exited with {code}")
    finally:
        if app and app.p.poll() is None:
            app.p.kill()
            app.p.wait()
    # The app stops the daemon it started.
    r = run([szn_bin, "--json"] + (["--data-dir", given] if given else []) + ["status"])
    if r.returncode == 0:
        raise Fail(f"the daemon still answers after the app quit: {r.stdout[:300]}")
    print("the app quit and stopped the daemon")
    log = node / "daemon.log"
    lines = log.read_text(encoding="utf-8", errors="replace").splitlines() if log.exists() else []
    print("daemon.log ends:", *lines[-5:], sep="\n  ")
    said = [line for line in lines if OPEN_DRIVE in line]
    if len(said) != (1 if o.fat else 0):
        raise Fail(f"daemon.log says {len(said)} times that the keys are {OPEN_DRIVE}, not {1 if o.fat else 0}")
    if said:
        print("daemon.log says:", said[0])
    if o.portable:
        made = [str(d) for d, was in before.items() if d.exists() and not was]
        if made:
            raise Fail(f"a portable install wrote to the user's profile: {made}")
        print("the portable folder holds:", sorted(p.name for p in app_bin.parent.iterdir()))
        print("its data folder holds:", sorted(p.name for p in node.iterdir()))
        if not (node / "app").is_dir():
            print("(the app saved no settings of its own in this run)")
        shutil.rmtree(node, ignore_errors=True)
        root_key.unlink()
    shutil.rmtree(scratch, ignore_errors=True)
    print("OK")


if __name__ == "__main__":
    try:
        main()
    except Fail as e:
        print("FAIL", e, file=sys.stderr)
        sys.exit(1)
