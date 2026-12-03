#!/usr/bin/env python3
"""Runs a built package's programs once, on the system it was built for (build.yml runs it after packaging, on
Windows and macOS): `szn` makes a throwaway node; the desktop app starts offscreen in control mode (see
crates/szn-app/qml/Driver.qml), with that node's data folder; its Start button starts `szn daemon` from beside the
app; the app connects and shows its first page; it quits, and the daemon it started stops with it.

    python3 -I tools/smoke/smoke.py <folder of szn and sazanami> <empty scratch folder>

Only the standard library, so that it runs with any Python 3.9 or later.
"""

import json
import os
import queue
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

EXE = ".exe" if os.name == "nt" else ""


class Fail(Exception):
    pass


def szn(bin_dir, *args, timeout=60):
    """`szn --json …`: its JSON answer."""
    r = subprocess.run([str(bin_dir / f"szn{EXE}"), "--json", *map(str, args)], capture_output=True,
                       encoding="utf-8", timeout=timeout, stdin=subprocess.DEVNULL)
    if r.returncode != 0:
        raise Fail(f"szn {args}: exit {r.returncode}: {r.stderr.strip()[-500:]}")
    return json.loads(r.stdout) if r.stdout.strip() else None


class App:
    """The app in control mode: one JSON command per line on stdin, one answer per line on stdout."""

    def __init__(self, binary, data_dir):
        env = dict(os.environ, QT_QPA_PLATFORM="offscreen", QT_QUICK_BACKEND="software", QT_FORCE_STDERR_LOGGING="1")
        for k in ("SZN_DATA_DIR", "SZN_CONFIG"):
            env.pop(k, None)
        self.p = subprocess.Popen([str(binary), "--control", "--data-dir", str(data_dir)], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, env=env)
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


def main():
    # The programs write UTF-8; so does this script, whatever the system's code page (Windows).
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    bin_dir, scratch = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
    node = scratch / "node"
    node.mkdir(parents=True)
    # Local addresses only, nothing announced on the network; the download folder in the scratch folder, under a
    # name that is not ASCII.
    downloads = scratch / "Téléchargements 音楽"
    conf = {
        "api_listen": "127.0.0.1:0", "p2p_listen": ["/ip4/127.0.0.1/tcp/0"], "bootstrap": [], "mdns": False,
        "upnp": False, "relay_server": False, "accuraterip": False, "download_dir": str(downloads),
    }
    (node / "config.toml").write_text("".join(f"{k} = {json.dumps(v)}\n" for k, v in conf.items()), encoding="utf-8")

    r = subprocess.run([str(bin_dir / f"szn{EXE}"), "--version"], capture_output=True, encoding="utf-8", timeout=60)
    print("szn --version:", r.stdout.strip())
    # A throwaway identity, made for this run only; its words are not printed.
    szn(bin_dir, "--data-dir", node, "init", "--root-key-out", scratch / "root.key")
    print("node made in", node)

    app = None
    try:
        app = App(bin_dir / f"sazanami{EXE}", node)
        print("the app is ready")
        app.wait("the Start button", "return !!d.find('start');")
        app.cmd({"cmd": "click", "name": "start"})
        app.wait("the connection", "return App.inflight === 0 && App.ready && !!d.find('page');")
        print("connected; the app shows:", " | ".join(app.cmd({"cmd": "texts"})[:25]))
        st = szn(bin_dir, "--data-dir", node, "status")
        print("daemon:", {k: st.get(k) for k in ("fp", "data_dir", "download_dir", "library_folders")})
        if Path(st["download_dir"]).resolve() != downloads.resolve() or not downloads.is_dir():
            raise Fail(f"the download folder is {st['download_dir']}, not {downloads}")
        if st["library_folders"] != 1:
            raise Fail("the download folder is not a library folder")
        app.cmd({"cmd": "quit"})
        code = app.p.wait(timeout=60)
        if code != 0:
            raise Fail(f"the app exited with {code}")
    finally:
        if app and app.p.poll() is None:
            app.p.kill()
            app.p.wait()
    # The app stops the daemon it started.
    r = subprocess.run([str(bin_dir / f"szn{EXE}"), "--data-dir", str(node), "status"], capture_output=True,
                       encoding="utf-8", timeout=60, stdin=subprocess.DEVNULL)
    if r.returncode == 0:
        raise Fail(f"the daemon still answers after the app quit: {r.stdout[:300]}")
    print("the app quit and stopped the daemon")
    log = node / "daemon.log"
    if log.exists():
        print("daemon.log ends:", *log.read_text(encoding="utf-8", errors="replace").splitlines()[-5:], sep="\n  ")
    shutil.rmtree(scratch, ignore_errors=True)
    print("OK")


if __name__ == "__main__":
    try:
        main()
    except Fail as e:
        print("FAIL", e, file=sys.stderr)
        sys.exit(1)
