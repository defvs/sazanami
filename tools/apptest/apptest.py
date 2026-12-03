#!/usr/bin/env python3
"""Tests of the native app: the real `sazanami` binary, offscreen, drives bob's real daemon in the world
tools/uitest/seed.py builds, through every page and the main actions; checks that peer-controlled text stays plain
text; and saves screenshots of every page in light and dark, at 800×600 and 1440×900, at device pixel ratio 1 and 2.

    heavy run --mem 8G --label sazanami-app:apptest -- python3 -I tools/apptest/apptest.py \\
        --bin $CARGO_TARGET_DIR/release --data ~/.cache/sazanami/app/apptest \\
        --scratch /workspace/sazanami/scratch/app/apptest --shots /workspace/sazanami/scratch/app/shots

`--bin` holds `sazanami`, `szn` and `szn-fixtures`. `--data` holds the node data folders (local disk) and the app's
settings; `--scratch` the generated releases, downloads and the app's logs; `--shots` the screenshots
(`NN-page-theme-WxH@Sx.png`, emptied first). `--only a,b` runs some steps (the world is still seeded fresh);
`--no-shots` skips screenshots. Every node and app is stopped at the end, also on failure. Runs with the system
Python (seed.py needs Pillow); the app runs with QT_QPA_PLATFORM=offscreen and Qt Quick's software renderer.
"""

import argparse
import importlib
import json
import os
import re
import shutil
import sys
import time
import traceback
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE.parent / "uitest"))

from driver import App, Fail, need  # noqa: E402

T0 = time.time()
THEMES = ("light", "dark")
SIZES = ((800, 600), (1440, 900))
SCALES = (1, 2)

# The steps, in order; each is a function `check_<name>(t)` in one of the check modules, returning a line for the log.
STEPS = [
    "connect", "login_link", "setup", "setup_plain", "setup_words", "setup_file", "first_run", "import",
    "import_outside", "import_hostile", "follow", "quota", "library", "search", "release", "log", "hostile_release",
    "curator", "second_identity", "downloads", "files", "keyboard", "theme", "pages",
]
# Earlier modules win when two define a step.
MODULES = ["checks_people", "checks_release", "checks_quota", "checks_setup", "checks_core"]

# QML warnings in the app's log that fail a step.
LOG_BAD = re.compile(r"qrc:/qt/qml/net/sazanami|TypeError|ReferenceError|Binding loop|QML \w+: |Unable to assign")


def log(msg):
    print(f"[{time.time() - T0:7.1f}s] {msg}", flush=True)


def wait_for(what, fn, timeout=30, every=0.25):
    end = time.time() + timeout
    last = None
    while time.time() < end:
        try:
            v = fn()
            if v:
                return v
        except Fail as e:
            last = e
        time.sleep(every)
    raise Fail(f"timed out waiting for {what}" + (f" ({last})" if last else ""))


class Api:
    """A node's local API with its bearer token (as the CLI uses it)."""

    def __init__(self, node):
        self.base = node["api"]
        self.token = Path(node["token_file"]).read_text().strip()

    def __call__(self, path, body=None):
        req = urllib.request.Request(self.base + path, method="POST" if body is not None else "GET")
        req.add_header("Authorization", f"Bearer {self.token}")
        req.add_header("User-Agent", "sazanami-apptest")
        data = None
        if body is not None:
            req.add_header("Content-Type", "application/json")
            data = json.dumps(body).encode()
        try:
            with urllib.request.urlopen(req, data=data, timeout=60) as r:
                return json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            raise Fail(f"{path}: {e.code} {e.read()[:300]!r}") from e


class T:
    """What the checks get: the app (`app`, device pixel ratio 1), the seed state (`st`), bob's API (`api`),
    screenshots (`shoot`) and the plain-text guard (`guard`)."""

    def __init__(self, a, st):
        self.a = a
        self.st = st
        self.bin = Path(a.bin)
        self.data = Path(a.data)
        self.scratch = Path(a.scratch)
        self.shots = Path(a.shots)
        self.bob = st["nodes"]["bob"]
        self.api = Api(self.bob)
        self.n = 0
        self.apps = []
        self.app = self.open(self.bob["data_dir"], "app")
        self.app2 = None
        self.log_at = {}

    def open(self, data_dir, name, scale=1, size=(1440, 900), env=None):
        """Starts an app (closed at the end)."""
        cfg = self.data / "config" / name
        app = App(self.bin / "sazanami", data_dir, cfg, self.scratch / f"{name}.log", scale=scale, size=size, env=env)
        self.apps.append(app)
        return app

    def close(self, app):
        app.quit()
        if app in self.apps:
            self.apps.remove(app)

    def connected(self, app, timeout=30):
        app.wait("connected", "return App.ready && !!d.find('page');", timeout)
        app.idle()

    def shoot(self, name, prepare=None, scales=SCALES, views=None, app=None):
        """Screenshots of what the app shows now, in every theme and size; at device pixel ratio 2 a second app goes
        to the same page as bob's identity does, then runs `prepare(app2)` (to open the same dialog, say)."""
        if self.a.no_shots:
            return
        self.n += 1
        app = app or self.app
        views = views or [(th, sz) for th in THEMES for sz in SIZES]
        for scale in scales:
            target = app
            if scale != 1:
                if app is not self.app:
                    continue
                if self.app2 is None:
                    self.app2 = self.open(self.bob["data_dir"], "app2", scale=2)
                    self.connected(self.app2)
                target = self.app2
                same = app.js("return [App.route, App.actAs];")
                target.js(f"if (App.actAs !== {json.dumps(same[1])}) App.setAs({json.dumps(same[1])}); return true;")
                target.js("d.closePopups(); return true;")
                target.go(same[0])
                if prepare:
                    prepare(target)
                    target.idle()
            for theme, (w, h) in views:
                target.theme(theme == "dark")
                target.size(w, h)
                target.idle()
                time.sleep(0.05)
                target.grab(self.shots / f"{self.n:02d}-{name}-{theme}-{w}x{h}@{scale}x.png")
        app.theme(False)
        app.size(1440, 900)
        app.idle()

    def guard(self, app=None):
        """Every text element shows plain text; no error left unhandled; no QML warning in the log."""
        app = app or self.app
        bad = app.not_plain()
        need(not bad, f"text elements not in plain text: {bad[:3]}")
        err = app.js("const e = d.find('app-error'); return e ? e.text : '';")
        need(not err, f"error shown: {err}")
        self.log_check(app)

    def log_check(self, app):
        text = app.log_path.read_bytes()
        at = self.log_at.get(app.log_path, 0)
        self.log_at[app.log_path] = len(text)
        bad = [ln for ln in text[at:].decode(errors="replace").splitlines() if LOG_BAD.search(ln)]
        need(not bad, "QML warnings: " + " | ".join(bad[:4]))

    def texts(self, app=None):
        return (app or self.app).texts()

    def end(self):
        for app in list(self.apps):
            try:
                self.log_check(app)
            except Fail as e:
                log(f"at the end: {e}")
            try:
                app.quit()
            except Exception as e:
                log(f"at the end: {e}")
        self.apps = []


def find_step(name):
    for m in MODULES:
        try:
            mod = importlib.import_module(m)
        except ModuleNotFoundError:
            continue
        fn = getattr(mod, f"check_{name}", None)
        if fn:
            return fn
    return None


def run(a):
    import seed  # Pillow

    data = Path(a.data).expanduser().resolve()
    scratch = Path(a.scratch).resolve()
    a.data, a.scratch = data, scratch
    a.shots = Path(a.shots).resolve()
    a.shots.mkdir(parents=True, exist_ok=True)
    for old in a.shots.glob("*.png"):
        old.unlink()
    if (data / "config").exists():
        shutil.rmtree(data / "config")
    scratch.mkdir(parents=True, exist_ok=True)
    for old in scratch.glob("*.log"):
        old.unlink()
    log("seeding")
    st = seed.setup(a.bin, data, scratch / "seed", follow=False)
    log(f"seeded in {st['setup_seconds']} s; bob at {st['nodes']['bob']['api']}")
    steps = [s for s in STEPS if not a.only or s in a.only.split(",")]
    results = []
    t = None
    try:
        t = T(a, st)
        t.connected(t.app, 60)
        for name in steps:
            fn = find_step(name)
            if fn is None:
                log(f"skipped: {name} (not written yet)")
                results.append(("skipped", name))
                continue
            try:
                msg = fn(t)
                t.guard()
                log(f"ok: {name}: {msg}")
                results.append(("ok", f"{name}: {msg}"))
            except Exception as e:
                try:
                    t.app.grab(a.shots / f"fail-{name}.png")
                except Exception:
                    pass
                log(f"FAILED: {name}: {e}")
                traceback.print_exc()
                results.append(("FAILED", f"{name}: {e}"))
                if not a.go_on:
                    break
                # The next step starts from the library, with no dialog open.
                try:
                    t.app.js("d.closePopups(); App.setAs(''); App.go('/'); return true;")
                    t.app.idle()
                except Exception:
                    pass
    finally:
        try:
            if t:
                t.end()
        finally:
            seed.teardown(st)
        log("nodes stopped")
    bad = [m for s, m in results if s == "FAILED"]
    skipped = [m for s, m in results if s == "skipped"]
    log(f"{sum(1 for s, _ in results if s == 'ok')} passed, {len(bad)} failed, {len(skipped)} skipped; "
        f"screenshots in {a.shots} ({len(list(a.shots.glob('*.png')))})")
    return 1 if bad else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", type=Path, required=True, help="folder with sazanami, szn and szn-fixtures")
    ap.add_argument("--data", type=Path, required=True, help="node data folders and app settings (local disk)")
    ap.add_argument("--scratch", type=Path, required=True, help="generated releases, downloads and app logs")
    ap.add_argument("--shots", type=Path, required=True, help="screenshot folder (emptied of PNGs first)")
    ap.add_argument("--only", help="comma-separated steps to run")
    ap.add_argument("--no-shots", action="store_true", help="no screenshots")
    ap.add_argument("--go-on", action="store_true", help="run the later steps after a failure")
    a = ap.parse_args()
    try:
        return run(a)
    except Fail as e:
        log(f"FAILED: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
