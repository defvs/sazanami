#!/usr/bin/env python3
"""Tests of the native app: the real `sazanami` binary, offscreen, drives bob's real daemon in the world
tools/uitest/seed.py builds: the shell (connection, first-start setup, tabs, menus, import, closing and keep sharing),
the Library (search, filters, sorts, chips, pages, marks, menus), the player; checks that peer-controlled text stays
plain text; and saves screenshots of every screen in light and dark, at 1440×900 and 800×600.

    heavy run --mem 8G --label sazanami-app:apptest -- python3 -I tools/apptest/apptest.py \\
        --bin $CARGO_TARGET_DIR/release --data ~/.cache/sazanami/app/apptest \\
        --scratch /workspace/sazanami/scratch/app/apptest --shots /workspace/sazanami/scratch/app/shots

`--bin` holds `sazanami`, `szn` and `szn-fixtures`. `--data` holds the node data folders (local disk) and the app's
settings; `--scratch` the generated releases, downloads and the app's logs; `--shots` the screenshots
(`NN-screen-theme-WxH.png`, emptied first). `--only a,b` runs some steps (the world is still seeded fresh);
`--no-shots` skips screenshots; `--scale 2` runs the app at device pixel ratio 2. Every node and app is stopped at the
end, also on failure. Runs with the system Python (seed.py needs Pillow); the app runs with QT_QPA_PLATFORM=offscreen
(a 2560 × 1600 screen, set in driver.py) and Qt Quick's software renderer.

The steps live in the `checks_*.py` modules beside this file: each has `ORDER` (modules run by it, then by name),
`STEPS` (its step names, in order) and a function `check_<step>(t)` per step, returning a line for the log. A new
module adds its own steps without changing this file. A module with `NAMED_ONLY = True` (steps that need the world just
as seeded) runs only the steps `--only` names.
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
SIZES = ((1440, 900), (800, 600))


def modules():
    """The check modules, in their order."""
    mods = []
    for f in sorted(HERE.glob("checks_*.py")):
        mods.append(importlib.import_module(f.stem))
    return sorted(mods, key=lambda m: (getattr(m, "ORDER", 100), m.__name__))


def all_steps(only=None):
    """(name, check) of the steps to run: those `only` names, else all but the steps of `NAMED_ONLY` modules."""
    return [(name, getattr(m, f"check_{name}", None)) for m in modules()
            if only or not getattr(m, "NAMED_ONLY", False)
            for name in getattr(m, "STEPS", []) if not only or name in only]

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
    """What the checks get: the app (`app`), the seed state (`st`), bob's API (`api`), screenshots (`shoot`) and the
    plain-text guard (`guard`)."""

    def __init__(self, a, st):
        self.a = a
        self.st = st
        self.bin = Path(a.bin)
        self.data = Path(a.data)
        self.scratch = Path(a.scratch)
        self.shots = Path(a.shots)
        self.scale = a.scale
        self.bob = st["nodes"]["bob"]
        self.api = Api(self.bob)
        self.n = 0
        self.apps = []
        self.app = self.open(self.bob["data_dir"], "app")
        self.log_at = {}

    def open(self, data_dir, name, size=(1440, 900), env=None, scale=None):
        """Starts an app (closed at the end)."""
        cfg = self.data / "config" / name
        app = App(self.bin / "sazanami", data_dir, cfg, self.scratch / f"{name}.log", scale=scale or self.scale,
                  size=size, env=env)
        self.apps.append(app)
        return app

    def close(self, app):
        app.quit()
        if app in self.apps:
            self.apps.remove(app)

    def connected(self, app, timeout=30):
        app.wait("connected", "return App.ready && !!d.find('shell');", timeout)
        app.idle()

    def shoot(self, name, prepare=None, views=None, app=None, window="", filters=False):
        """Screenshots of what the app shows now (or of one of its windows, by objectName), in every theme and size;
        `prepare(app)` runs again after each change (to reopen a menu, say). As in the mockup's shots, the 800-wide
        ones hide the Library's filter pane unless `filters` (a shot of the filters)."""
        if self.a.no_shots:
            return
        self.n += 1
        app = app or self.app
        views = views or [(th, sz) for th in THEMES for sz in SIZES]
        was = (app.js("return Theme.store.theme;"), app.at, app.js("return Nav.filtersShown;"))
        try:
            for theme, (w, h) in views:
                app.theme(theme == "dark")
                app.size(w, h)
                app.js(f"Nav.filtersShown = {json.dumps(bool(was[2] and (filters or w >= 1000)))}; return true;")
                app.cmd({"cmd": "park"})
                app.idle()
                if prepare:
                    app.js("d.closePopups(); return true;")
                    app.idle()
                    prepare(app)
                    app.idle()
                if window == "download-window":
                    # As the mockup's: shorter beside an 800 × 600 main window.
                    app.js(f"const x = d.shell().download; x.width = 780; x.height = {720 if w >= 1000 else 580}; return true;")
                    app.idle()
                app.frame()
                time.sleep(0.05)
                app.grab(self.shots / f"{self.n:02d}-{name}-{theme}-{w}x{h}.png", window)
        finally:
            # Back to the colours and size the app had.
            if prepare:
                app.js("d.closePopups(); return true;")
            app.js(f"Theme.store.theme = {json.dumps(was[0])}; Nav.filtersShown = {json.dumps(bool(was[2]))}; "
                   "return true;")
            app.size(*was[1])
            app.idle()

    def guard(self, app=None):
        """Every text element shows plain text; no QML warning in the log."""
        app = app or self.app
        bad = app.not_plain()
        need(not bad, f"text elements not in plain text: {bad[:3]}")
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
    # bob follows alice and carol: the Library shows their releases (on the network), notes and people.
    st = seed.setup(a.bin, data, scratch / "seed", follow=True)
    log(f"seeded in {st['setup_seconds']} s; bob at {st['nodes']['bob']['api']}")
    steps = all_steps(a.only.split(",") if a.only else None)
    results = []
    t = None
    try:
        t = T(a, st)
        t.connected(t.app, 60)
        for name, fn in steps:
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
                    t.app.js("d.closePopups(); App.setAs(''); Nav.reset(); return true;")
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
    ap.add_argument("--scale", type=int, default=1, help="device pixel ratio of the app (1 or 2)")
    a = ap.parse_args()
    try:
        return run(a)
    except Fail as e:
        log(f"FAILED: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
