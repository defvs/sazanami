"""Runs the native app (`sazanami --control`) offscreen and drives it through its control channel: one JSON command
per line on stdin, one JSON answer per line on stdout (see crates/szn-app/qml/Driver.qml)."""

import json
import os
import select
import subprocess
import time
from pathlib import Path


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


class App:
    def __init__(self, binary, data_dir, config_dir, log_path, scale=1, size=(1440, 900), env=None):
        e = dict(os.environ)
        Path(config_dir).mkdir(parents=True, exist_ok=True)
        # The offscreen platform's screen is 800 × 600 unless told: a screen as large as a desktop's, so that a separate
        # window keeps its own size (it is made to fit the screen) and a screenshot sets the size it wants.
        screens = Path(config_dir) / "offscreen.json"
        screens.write_text(json.dumps({"screens": [{"name": "shot", "x": 0, "y": 0, "width": 2560, "height": 1600,
                                                    "logicalDpi": 96, "logicalBaseDpi": 96, "dpr": 1}]}))
        e.update({
            "QT_QPA_PLATFORM": f"offscreen:configfile={screens}",
            "QT_QUICK_BACKEND": "software",
            "QT_SCALE_FACTOR": str(scale),
            "QT_FORCE_STDERR_LOGGING": "1",
            "XDG_CONFIG_HOME": str(config_dir),
            "LANG": "C.UTF-8",
            # The player's null sink: tracks play at real time, to no device.
            "SZN_AUDIO_OUTPUT": "none",
            # The controls' hover on, as on a desktop (the offscreen platform's style hint can leave it off).
            "QT_QUICK_CONTROLS_HOVER_ENABLED": "1",
        })
        e.pop("SZN_DATA_DIR", None)
        e.update(env or {})
        self.log_path = Path(log_path)
        self.log = open(self.log_path, "ab")
        args = [str(binary), "--control"]
        if data_dir is not None:
            args += ["--data-dir", str(data_dir)]
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, env=e)
        self.buf = b""
        self.seq = 0
        self.scale = scale
        try:
            ready = self._line(30)
            need(ready.get("ready"), f"app not ready: {ready}")
            self.size(*size)
        except BaseException as e:
            # A start that failed (QML that did not load, say) leaves no app behind.
            self.p.kill()
            self.p.wait()
            self.log.close()
            if isinstance(e, Fail):
                tail = self.log_path.read_text(errors="replace").strip().splitlines()[-4:]
                raise Fail(f"{e}; the app's log ends: {' | '.join(tail)}") from e
            raise

    def _line(self, timeout):
        end = time.time() + timeout
        while b"\n" not in self.buf:
            left = end - time.time()
            if left <= 0:
                raise Fail("the app did not answer")
            r, _, _ = select.select([self.p.stdout], [], [], left)
            if not r:
                continue
            chunk = os.read(self.p.stdout.fileno(), 65536)
            if not chunk:
                raise Fail(f"the app exited ({self.p.poll()}); see {self.log_path}")
            self.buf += chunk
        line, self.buf = self.buf.split(b"\n", 1)
        return json.loads(line)

    def cmd(self, c, timeout=30):
        self.seq += 1
        c = dict(c, id=self.seq)
        self.p.stdin.write((json.dumps(c) + "\n").encode())
        self.p.stdin.flush()
        while True:
            a = self._line(timeout)
            if a.get("id") == self.seq:
                break
        if not a.get("ok"):
            raise Fail(f"{c.get('cmd')} {c.get('name') or c.get('text') or c.get('js', '')[:80]}: {a.get('error')}")
        return a.get("value")

    def js(self, body):
        return self.cmd({"cmd": "eval", "js": body})

    def wait(self, what, body, timeout=30, every=0.1):
        """Waits until the JS function body returns a truthy value (and no request is in flight)."""
        end = time.time() + timeout
        last = None
        while time.time() < end:
            try:
                v = self.js(f"if (App.inflight > 0) return null; {body}")
                if v:
                    return v
            except Fail as e:
                last = e
            time.sleep(every)
        raise Fail(f"timed out waiting for {what}" + (f" ({last})" if last else ""))

    def idle(self, timeout=30):
        """Waits until no request is in flight and no picture is loading, twice in a row."""
        self.wait("idle", "return App.inflight === 0 && !d.all().some((it) => it.status === 'loading' && d.shown(it));", timeout)
        time.sleep(0.15)
        self.wait("idle", "return App.inflight === 0 && !d.all().some((it) => it.status === 'loading' && d.shown(it));", timeout)

    def open(self, kind, id, ready=None, timeout=30):
        """Opens a Library page (`release`, `artist`, `user`) as a click on it would."""
        self.js(f"Nav.open({json.dumps(kind)}, {json.dumps(id)}); return true;")
        if ready:
            self.wait(f"{kind} {id}: {ready}", ready, timeout)
        self.idle(timeout)

    def frame(self, timeout=5):
        """Waits until the window has rendered a frame from now (layouts polished)."""
        n = self.cmd({"cmd": "frame"})
        end = time.time() + timeout
        while self.cmd({"cmd": "frames"}) <= n:
            if time.time() > end:
                raise Fail("no frame rendered")
            time.sleep(0.005)

    def _at(self, cmd, name, text, index, **extra):
        self.frame()
        c = {"cmd": cmd, "index": index, **extra}
        if name:
            c["name"] = name
        else:
            c["text"] = text
        return self.cmd(c)

    def click(self, name=None, text=None, index=0, right=False):
        return self._at("click", name, text, index, right=right)

    def dclick(self, name=None, text=None, index=0):
        return self._at("dclick", name, text, index)

    def hover(self, name=None, text=None, index=0):
        return self._at("hover", name, text, index)

    def has(self, name=None, text=None):
        if name:
            return self.js(f"return !!d.find({json.dumps(name)});")
        return self.js(f"return !!d.byText({json.dumps(text)});")

    def type(self, text):
        return self.cmd({"cmd": "type", "text": text})

    def fill(self, name, text, index=0):
        """Focuses a field, clears it and types into it."""
        self.cmd({"cmd": "focus", "name": name, "index": index})
        # A window of its own takes the focus a moment after it is asked to: typing waits for it. (Every window of the
        # app reads `active` while one of them is, so the window's own focus item tells.)
        at = f"d.find({json.dumps(name)}, {index})"
        self.wait(f"{name} focused", f"const f = {at}; return !!f && f.activeFocus && d.windowOf(f).activeFocusItem === f && d.focusWin() === d.windowOf(f);", 10)
        self.js(f"const f = {at}; if (f.selectAll) {{ f.selectAll(); f.remove(0, f.length); }} return true;")
        self.type(text)

    def key(self, key, mods=0):
        return self.cmd({"cmd": "key", "key": key, "mods": mods})

    def texts(self):
        return self.cmd({"cmd": "texts"})

    def not_plain(self):
        return self.cmd({"cmd": "plain"})

    def size(self, w, h):
        self.cmd({"cmd": "size", "w": w, "h": h})
        self.at = (w, h)

    def theme(self, dark):
        self.js(f"Theme.store.theme = {json.dumps('dark' if dark else 'light')}; return true;")

    def grab(self, path, window=""):
        need(self.cmd({"cmd": "grab", "path": str(path), "window": window}), f"grab {path}")

    def close_window(self):
        """The main window's close button."""
        return self.cmd({"cmd": "close"})

    def quit(self):
        try:
            self.cmd({"cmd": "quit"}, timeout=10)
        except (Fail, OSError):
            pass
        try:
            self.p.wait(20)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        self.log.close()
