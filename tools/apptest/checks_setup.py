"""Checks of the first-start setup, from an empty data folder (the identity, which makes the node; the name and the
download folder; someone to follow; the music folder and the rips in it), and of "Add an identity" on a running node.

Each setup has a data folder of its own (with a settings file written first, so that its node reaches the seeded
world and nothing else), a home folder of its own (where the root key file goes by default) and an app of its own.
Every identity here is a throwaway made for the test; the words and passphrases are never printed."""

import json
import os
import shutil
import subprocess
import time
from pathlib import Path

from checks_core import alive, js_str
from checks_release import open_page
from driver import Fail, need

THEMES = ("light", "dark")
SIZES = ((800, 600), (1440, 900))
# Throwaway passphrases (test identities only).
PASS_NEW = "throwaway passphrase for a test"
PASS_SEED = "another throwaway passphrase"
PASS_RESTORED = "restored with a throwaway passphrase"
AGE_MAGIC = b"age-encryption.org/v1"


# ---------------------------------------------------------------------------------------------------------------
# Helpers


def szn(t, *args, data_dir=None, passphrase=None):
    """`szn --json …`; the passphrase in its environment (never on its command line)."""
    cmd = [str(t.bin / "szn"), "--json"]
    if data_dir:
        cmd += ["--data-dir", str(data_dir)]
    cmd += [str(a) for a in args]
    env = {k: v for k, v in os.environ.items() if k not in ("SZN_DATA_DIR", "SZN_CONFIG", "SZN_PASSPHRASE")}
    if passphrase is not None:
        env["SZN_PASSPHRASE"] = passphrase
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=120, env=env, stdin=subprocess.DEVNULL)
    need(r.returncode == 0, f"szn {args[0]}: {r.stderr.strip()[-300:]}")
    return json.loads(r.stdout)


def words_of(t, file, passphrase=None):
    """The recovery words of a root key file, as `szn identity words` gives them."""
    return szn(t, "identity", "words", file, passphrase=passphrase)["words"].split()


def encrypted(file):
    with open(file, "rb") as f:
        return f.read(len(AGE_MAGIC)) == AGE_MAGIC


def seeded(t, which):
    """A throwaway node made with `szn init` for "I already have one": "words" (a plain root key file) or "file" (a
    root key file with a passphrase). Its identity, root key file and words."""
    cache = t.__dict__.setdefault("setup_seeds", {})
    if which not in cache:
        d = t.data / f"setup-seed-{which}"
        shutil.rmtree(d, ignore_errors=True)
        d.mkdir(parents=True)
        root = d / "seed-root.key"
        args = ["init", "--root-key-out", root]
        pp = PASS_SEED if which == "file" else None
        if pp:
            args.append("--passphrase")
        v = szn(t, *args, data_dir=d / "node", passphrase=pp)
        cache[which] = {"key": v["identity"], "root": root, "passphrase": pp, "words": words_of(t, root, pp)}
    return cache[which]


def node_config(t):
    """A test node's settings: the seeded world as its bootstrap, local addresses only, small caches; the download
    folder left to its default."""
    boot = [t.st["nodes"][n]["p2p"] for n in ("alice", "carol", "dave", "erin")]
    conf = {
        "api_listen": "127.0.0.1:0", "p2p_listen": ["/ip4/127.0.0.1/tcp/0"], "bootstrap": boot, "mdns": False,
        "upnp": False, "relay_server": False, "assume_reachable": True, "accuraterip": False,
        "sync_interval_secs": 15, "announce_tick_secs": 2, "rescan_minutes": 0, "watch": False,
        "track_cache_bytes": 64 << 20, "outboard_cache_bytes": 16 << 20, "entry_cache_bytes": 16 << 20,
    }
    return "".join(f"{k} = {json.dumps(v)}\n" for k, v in conf.items())


def music_folder(t, name, rips, known=False):
    """A music folder of synthetic rips (`szn-fixtures`), with a copy of alice's Harbor Lights when `known`."""
    d = t.scratch / name
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    for album, seed in rips:
        r = subprocess.run([str(t.bin / "szn-fixtures"), str(d), "--album", album, str(seed), "2", "4"],
                           capture_output=True, text=True, timeout=120)
        need(r.returncode == 0, f"szn-fixtures: {r.stderr[-300:]}")
    if known:
        harbor = Path(t.st["paths"]["harbor_alice"])
        shutil.copytree(harbor, d / harbor.name)
    return d


class Setup:
    """A data folder without a node and an app on it."""

    def __init__(self, t, name, scale=1):
        self.t = t
        self.name = name
        self.dir = t.data / f"setup-{name}"
        self.home = t.data / f"setup-{name}-home"
        for d in (self.dir, self.home):
            if d.exists():
                shutil.rmtree(d)
            d.mkdir(parents=True)
        (self.dir / "config.toml").write_text(node_config(t))
        self.log = t.scratch / f"setup-{name}.log"
        if self.log.exists():
            self.log.unlink()
        env = {"HOME": str(self.home), "XDG_CACHE_HOME": str(Path.home() / ".cache")}
        self.app = t.open(self.dir, f"setup-{name}", scale=scale, env=env)
        self.app.wait("the setup", "return Backend.state === 'no-node' && !!d.find('setup-new');", 30)
        self.secrets = []
        self.pid = None
        t.setup_now = self

    def api(self, path, body=None):
        from apptest import Api
        a = json.loads((self.dir / "api.json").read_text())
        self.pid = a.get("pid") or self.pid
        return Api({"api": f"http://{a['addr']}", "token_file": str(self.dir / "api.token")})(path, body)

    def shoot(self, name, prepare=None, views=None):
        shoot(self.t, self.app, name, prepare, views)

    def step(self, name, timeout=60):
        """Waits for a setup step (once the node runs, for the steps after the identity)."""
        marks = {"name": "setup-name", "follow": "setup-follow-key", "music": "setup-music", "rips": "setup-rip",
                 "review": "import-sign"}
        self.app.wait(f"the {name} step", f"const s = d.find('setup'); return !!s && s.step === {js_str(name)} && s.up "
                      f"&& !!d.find({js_str(marks[name])});", timeout)
        self.app.idle()

    def skip_to_library(self, frm):
        """Skips the steps from `frm` on, and lands on the library."""
        order = ["name", "follow", "music"]
        for s in order[order.index(frm):]:
            self.step(s)
            self.app.click("setup-skip")
        self.landed()

    def landed(self):
        self.app.wait("the library", "return !App.inSetup && App.ready && App.path === '/' && !!d.find('page') "
                      "&& !d.find('setup');", 60)
        self.app.idle()

    def check_secrets(self, extra_files=()):
        """The words and passphrases are in no log, settings file or other file of the node, the app or its home
        folder (root key files apart)."""
        needles = set()
        for s in self.secrets:
            if isinstance(s, list):
                needles.add(" ".join(s))
                needles.update(" ".join(s[i:i + 3]) for i in range(len(s) - 2))
            else:
                needles.add(s)
        needles = [n.encode() for n in needles if n]
        roots = [self.dir, self.home, self.t.data / "config" / f"setup-{self.name}"]
        files = [self.log, *extra_files]
        for r in roots:
            files += [p for p in r.rglob("*") if p.is_file()]
        keys = {p.resolve() for p in self.root_files()}
        seen = 0
        for f in files:
            if f.resolve() in keys or not f.exists():
                continue
            data = f.read_bytes()
            seen += 1
            for n in needles:
                need(n not in data, f"a recovery word sequence or passphrase is in {f}")
        return seen

    def root_files(self):
        return [p for r in (self.home, self.dir.parent / f"setup-{self.name}-keys") if r.exists()
                for p in r.rglob("*.key")]

    def close(self):
        """Quits the app; the daemon it started stops with it."""
        try:
            self.api("/api/status")
        except Exception:
            pass
        self.t.close(self.app)
        if self.pid:
            end = time.time() + 30
            while alive(self.pid) and time.time() < end:
                time.sleep(0.2)
            need(not alive(self.pid), f"the daemon of setup-{self.name} ({self.pid}) still runs after the app quit")


def shoot(t, app, name, prepare=None, views=None):
    """Screenshots in every theme and size at the app's device pixel ratio; the same number for the same name."""
    if t.a.no_shots:
        return
    nums = t.__dict__.setdefault("setup_shot_n", {})
    if name not in nums:
        t.n += 1
        nums[name] = t.n
    views = views or [(th, sz) for th in THEMES for sz in SIZES]
    for theme, (w, h) in views:
        app.theme(theme == "dark")
        app.size(w, h)
        app.idle()
        if prepare:
            prepare(app)
        app.frame()
        time.sleep(0.05)
        app.grab(t.shots / f"{nums[name]:02d}-{name}-{theme}-{w}x{h}@{app.scale}x.png")
    app.theme(False)
    app.size(1440, 900)
    app.idle()


def seg_pick(app, name, value):
    app.frame()
    ok = app.js(f"""const s = d.find({js_str(name)});
        const b = s ? s.children.find((c) => c.modelData && c.modelData[0] === {js_str(value)}) : null;
        if (!b) return false;
        d.click(b);
        return true;""")
    need(ok, f"no {value} in {name}")


def shown_words(app):
    w = app.js("return d.findAll('recovery-word').map((x) => [x.parent.index, x.text]);")
    return [x for _, x in sorted(w)]


def to_top(app):
    app.js("const s = d.find('setup') || d.find('page'); if (s) s.contentY = 0; return true;")


def reveal(name):
    return lambda a: a.js(f"const x = d.find({js_str(name)}); if (x) d.reveal(x); return true;")


def open_add(app):
    """The Identity page's "Add an identity"."""
    app.go("/identity", "return !!d.find('add-identity');")
    app.click("add-identity")
    app.wait("Add an identity", "return App.path === '/identity/add' && !!d.find('setup-new');")


def error_text(app):
    return app.js("const e = d.find('setup-error'); return e ? e.text : '';")


def failing(fn):
    """On failure: a screenshot of the setup's app and where the setup was."""
    def run(t, *args):
        t.setup_now = None
        try:
            return fn(t, *args)
        except Exception as e:
            s = t.setup_now
            if s is None:
                raise
            try:
                s.app.grab(t.shots / f"fail-setup-{s.name}.png")
                where = s.app.js("""const s = d.find('setup'); const r = d.find('review');
                    return JSON.stringify({path: App.path, step: s ? s.step : null, error: s ? s.error : null,
                        reviewId: s ? s.reviewId : null, queue: s ? s.queue.length : null,
                        review: r ? {id: r.importId, ready: r.ready, error: r.error, act: r.actError,
                            state: r.v ? r.v.state : null, blocked: r.v ? r.v.blocked : null} : null});""")
            except Exception as e2:
                where = f"(no state: {e2})"
            raise Fail(f"{e}; setup-{s.name}: {where}") from e
    return run


# ---------------------------------------------------------------------------------------------------------------
# The full setup: a new identity with a passphrase, every step done, then the Identity page and "Add an identity"


@failing
def full_setup(t, run, scale):
    st = t.st
    s = Setup(t, run, scale)
    app = s.app
    keys = t.data / f"setup-{run}-keys"
    shutil.rmtree(keys, ignore_errors=True)
    keys.mkdir(parents=True)
    t.guard(app)
    s.shoot("setup-identity")

    # "I already have one": its two forms (nothing made here).
    app.click("setup-have")
    app.wait("words form", "return !!d.find('recovery-input');")
    need(app.js("return d.find('root-file').text;") == str(s.home / "sazanami-root.key"), "the restored file's default")
    s.shoot("setup-have-words")
    seg_pick(app, "have-from", "file")
    app.wait("file form", "return !d.find('recovery-input') && d.find('root-file').text === '';")
    need(not app.has(name="passphrase"), "a passphrase field before a locked file is chosen")
    locked = seeded(t, "file")
    app.fill("root-file", str(locked["root"]))
    app.wait("the passphrase of a locked file", "return !!d.find('passphrase') && !d.find('passphrase-again');")
    need(app.js("return d.find('setup-make').text;") == "Continue", "the file form's button")
    s.shoot("setup-have-file")
    app.click("setup-back")
    app.wait("the choice", "return !!d.find('setup-new');")

    # A new identity, with a passphrase, its root key file where chosen.
    app.click("setup-new")
    app.wait("the new form", "return !!d.find('root-file') && !!d.find('passphrase');")
    need(app.js("return d.find('root-file').text;") == str(s.home / "sazanami-root.key"), "the default root key file")
    root = keys / "my root ✓.key"
    app.fill("root-file", str(root))
    app.fill("passphrase", PASS_NEW)
    app.fill("passphrase-again", PASS_NEW + "x")
    app.click("setup-make")
    app.wait("the mismatch", "return !!d.find('setup-error') && d.find('setup-error').text !== '';")
    need(error_text(app) == "The passphrases differ.", f"mismatch: {error_text(app)!r}")
    need(not root.exists() and app.js("return Backend.state;") == "no-node", "something was made with differing passphrases")
    app.fill("passphrase-again", PASS_NEW)
    need(error_text(app) == "", "the error stays after the passphrase is corrected")
    s.shoot("setup-new")
    app.click("setup-make")
    app.wait("the words", "return d.findAll('recovery-word').length === 24;", 90)
    words = shown_words(app)
    s.secrets += [words, PASS_NEW]
    need(root.exists() and encrypted(root), "the root key file is not written where chosen, with its passphrase")
    need((root.stat().st_mode & 0o077) == 0, "the root key file can be read by others")
    need(words == words_of(t, root, PASS_NEW), "the words shown are not the root key file's words")
    need(str(root) in app.texts(), "the root key file is not named")
    t.guard(app)
    s.shoot("setup-words")
    app.click("words-done")
    s.step("name")
    need(not app.js("return d.findAll('recovery-word').length;"), "the words are still shown")
    key = s.api("/api/status")["identity"]
    need(key == szn(t, "identity", "words", root, passphrase=PASS_NEW)["identity"], "the node's identity is not the root key's")
    ids = s.api("/api/identities")["identities"]
    need([(i["key"], i["state"]) for i in ids] == [(key, "active")], f"identities {ids}")

    # The name and the download folder.
    default_dl = app.js("return d.find('setup-download-dir').text;")
    need(default_dl == s.api("/api/status")["download_dir"], f"download folder shown {default_dl}")
    dl = t.scratch / f"setup-{run} downloads"
    shutil.rmtree(dl, ignore_errors=True)
    app.fill("setup-name", "Wren")
    app.fill("setup-download-dir", str(dl))
    t.guard(app)
    s.shoot("setup-name")
    app.click("setup-next")
    s.step("follow")
    need((s.api("/api/profile") or {}).get("name") == "Wren", "the name is not saved")
    need(s.api("/api/status")["download_dir"] == str(dl) and dl.is_dir(), "the download folder is not set")
    need(f"download_dir = {json.dumps(str(dl))}" in (s.dir / "config.toml").read_text(), "the download folder is not in config.toml")

    # Follow alice by her link.
    alice = st["nodes"]["alice"]
    need(app.has(name="setup-skip") and not app.has(name="setup-next"), "Skip before following")
    app.fill("setup-follow-key", alice["link"])
    app.click("setup-follow")
    app.wait("followed", "return d.texts().includes('Alice') && !!d.find('setup-next');", 60)
    following = [f["key"] for f in s.api("/api/follows")["following"]]
    need(alice["key"] in following, f"follows {following}")
    t.guard(app)
    s.shoot("setup-follow")
    app.click("setup-next")
    s.step("music")

    # The music folder: shared after the question; its rips.
    music = music_folder(t, f"setup-{run}-music", [("Paper Lanterns", 93), ("Glass Orchard", 94)], known=True)
    need(not app.has(name="setup-share"), "the share question before a folder")
    app.fill("setup-music", str(music))
    app.wait("the question", "return !!d.find('setup-share');")
    q = app.js("return d.find('setup-share-question').text;")
    need(q == f"Share {music}?", f"share question {q!r}")
    need("Anyone on the network can download the music in a shared folder." in app.texts(), "what sharing means")
    t.guard(app)
    s.shoot("setup-music")
    app.click("setup-share")
    s.step("rips", 60)
    folders = {f["path"]: f["shared"] for f in s.api("/api/library")["folders"]}
    need(folders.get(str(music)) is True, f"library folders {folders}")
    app.wait("the rips looked up", "const r = d.findAll('setup-rip'); return r.length === 3 && r.every((x) => !x.r.looking);", 120)
    rows = app.js("return d.findAll('setup-rip').map((x) => ({path: x.r.cand.path, signers: x.r.signers, tick: x.r.tick, "
                  "ticked: !!d.within(x, 'setup-rip-tick') && d.within(x, 'setup-rip-tick').checked, "
                  "known: d.within(x, 'setup-rip-known') ? d.within(x, 'setup-rip-known').text : ''}));")
    harbor = str(music / Path(st["paths"]["harbor_alice"]).name)
    known = [r for r in rows if r["signers"]]
    need([r["path"] for r in known] == [harbor], f"known rips {rows}")
    need(known[0]["known"].startswith("Signed by ") and "Alice" in known[0]["known"], f"known rip {known[0]}")
    unsigned = [r for r in rows if not r["signers"]]
    need(len(unsigned) == 2 and all(r["ticked"] for r in unsigned), f"unsigned rips {unsigned}")
    need(app.js("return d.find('setup-sign').enabled;"), "Sign is off")
    t.guard(app)
    s.shoot("setup-rips")

    # Sign the first after its review, skip the second.
    app.click("setup-sign")
    s.step("review")
    ready = "const r = d.find('review'); return !!r && r.ready && d.find('import-sign').enabled;"
    app.wait("the review", ready, 60)
    first_id = app.js("return d.find('setup').reviewId;")
    first = s.api(f"/api/import/{first_id}")["path"]
    need(first == unsigned[0]["path"], f"first review {first}")
    need(not app.has(name="import-discard"), "Discard in the setup's review")
    t.guard(app)
    s.shoot("setup-review")
    app.click("import-sign")
    app.wait("the second review", f"const s = d.find('setup'); if (!s || s.reviewId === '' || s.reviewId === {js_str(first_id)}) "
             f"return false; {ready}", 60)
    second_id = app.js("return d.find('setup').reviewId;")
    second = s.api(f"/api/import/{second_id}")["path"]
    need(second == unsigned[1]["path"], f"second review {second}")
    need(not app.js("return !!App.asker && App.asker.opened;"), "a question after Sign in the setup")
    app.click("import-skip")
    s.landed()
    cands = {c["path"]: c for c in s.api("/api/import/candidates")["candidates"]}
    need(cands.get(first, {}).get("imported"), f"{first} is not signed")
    need(not cands.get(second, {}).get("imported"), f"{second} was signed")
    t.guard(app)
    s.shoot("setup-library", views=[("light", (1440, 900)), ("dark", (800, 600))])

    # A download lands in the download folder.
    tides = st["records"]["tides"]
    open_page(app, tides["entry"])
    app.click("download")
    app.wait("the dialog", "return !!d.find('dl-start');")
    need(app.js("return d.find('dl-to').text;") == str(dl), "the dialog's folder is not the download folder")
    app.click("dl-start")
    end = time.time() + 120
    while True:
        job = next((j for j in s.api("/api/downloads")["downloads"] if j.get("record") == tides["entry"]), None)
        if job and job["state"] == "done":
            break
        need(not job or job["state"] in ("queued", "running", "waiting"), f"download {job}")
        need(time.time() < end, f"the download did not finish: {job}")
        time.sleep(0.5)
    flacs = list(dl.rglob("*.flac"))
    need(len(flacs) == len(tides["tracks"]), f"downloaded {flacs}")

    # The Identity page shows the download folder and changes it.
    app.go("/identity", "return !!d.find('download-dir') && d.find('download-dir').text !== '';")
    need(app.js("return d.find('download-dir').text;") == str(dl), "the Identity page's download folder")
    t.guard(app)
    s.shoot("identity-node", prepare=reveal("download-dir"))
    dl2 = t.scratch / f"setup-{run} downloads 2"
    shutil.rmtree(dl2, ignore_errors=True)
    app.fill("download-dir", str(dl2))
    app.click("download-dir-save")
    end = time.time() + 15
    while s.api("/api/status")["download_dir"] != str(dl2):
        need(time.time() < end, "the download folder did not change")
        time.sleep(0.2)
    need(f"download_dir = {json.dumps(str(dl2))}" in (s.dir / "config.toml").read_text(), "config.toml")
    app.wait("the new folder shown", f"return d.find('download-dir').text === {js_str(str(dl2))};")
    bad = t.scratch / "relative folder"
    app.fill("download-dir", "relative folder")
    app.click("download-dir-save")
    app.wait("refused", "return d.find('download-dir-error').text !== '';")
    need(s.api("/api/status")["download_dir"] == str(dl2) and not bad.exists(), "a relative folder was taken")

    # Add an identity on the running node: a new one, without a passphrase, its root key file at the default place.
    open_add(app)
    need("Add an identity" in app.texts(), "heading")
    t.guard(app)
    s.shoot("add-identity")
    app.click("setup-new")
    app.wait("the new form", "return !!d.find('root-file');")
    root2 = Path(app.js("return d.find('root-file').text;"))
    need(root2 == s.home / "sazanami-root.key", f"default root key file {root2}")
    app.click("setup-make")
    app.wait("the words", "return d.findAll('recovery-word').length === 24;", 60)
    words2 = shown_words(app)
    s.secrets.append(words2)
    need(root2.exists() and not encrypted(root2), "the second root key file")
    need(words2 == words_of(t, root2), "the second identity's words")
    t.guard(app)
    s.shoot("add-identity-words")
    app.click("words-done")
    app.wait("its name", "return !!d.find('identity-name');")
    key2 = szn(t, "identity", "words", root2)["identity"]
    app.fill("identity-name", "Wren Duo")
    t.guard(app)
    s.shoot("add-identity-name")
    app.click("setup-next")
    app.wait("the Identity page", f"return App.path === '/identity' && d.findAll('identity').length === 2;", 30)
    ids = s.api("/api/identities")["identities"]
    need([(i["key"], i["state"]) for i in ids] == [(key, "active"), (key2, "active")], f"identities {ids}")
    need((s.api(f"/api/profile?as={key2}") or {}).get("name") == "Wren Duo", "the second identity's name")
    need((s.api("/api/profile") or {}).get("name") == "Wren", "the first identity's name changed")
    t.guard(app)

    checked = s.check_secrets()
    s.close()
    return (f"@{scale}x: new identity with a passphrase (24 words = szn identity words, file where chosen, mode 600), "
            f"name, download folder (a download of {len(flacs)} tracks landed there; changed on the Identity page), "
            f"alice followed by link, music folder shared after the question, 3 rips (Harbor Lights signed by Alice, "
            f"2 ticked: one signed after its review, one skipped), Add an identity (words, name); "
            f"no word or passphrase in {checked} files")


def check_setup(t):
    """The whole setup at device pixel ratio 1, then again at 2 for its screenshots."""
    out = [full_setup(t, "a1", 1)]
    if not t.a.no_shots:
        out.append(full_setup(t, "a2", 2))
    return "; ".join(out)



# ---------------------------------------------------------------------------------------------------------------
# A new identity without a passphrase, every step skipped or declined


@failing
def check_setup_plain(t):
    s = Setup(t, "b")
    app = s.app
    app.click("setup-new")
    app.wait("the new form", "return !!d.find('root-file');")
    root = s.home / "sazanami-root.key"
    need(app.js("return d.find('root-file').text;") == str(root), "the default root key file")
    need(not app.js("return d.find('passphrase-again').enabled;"), "Again is on without a passphrase")
    app.click("setup-make")
    app.wait("the words", "return d.findAll('recovery-word').length === 24;", 90)
    words = shown_words(app)
    s.secrets.append(words)
    need(root.exists() and not encrypted(root), "the root key file (no passphrase)")
    need(words == words_of(t, root), "the words shown are not the root key file's words")
    app.click("words-done")
    s.step("name")
    default_dl = s.api("/api/status")["download_dir"]
    app.click("setup-skip")
    s.step("follow")
    need(not (s.api("/api/profile") or {}).get("name"), "a name was saved")
    need(s.api("/api/status")["download_dir"] == default_dl, "the download folder changed")
    need(not s.api("/api/follows")["following"], "someone was followed")
    app.click("setup-skip")
    s.step("music")
    music = music_folder(t, "setup-b-music", [("Copper Kettle", 95)])
    app.fill("setup-music", str(music))
    app.click("setup-no-share")
    s.step("rips", 60)
    folders = {f["path"]: f["shared"] for f in s.api("/api/library")["folders"]}
    need(folders.get(str(music)) is False, f"library folders {folders}")
    app.wait("the rip", "const r = d.findAll('setup-rip'); return r.length === 1 && !r[0].r.looking;", 120)
    app.click("setup-skip")
    s.landed()
    cands = s.api("/api/import/candidates")["candidates"]
    need([c["imported"] for c in cands if c["path"].startswith(str(music) + "/")] == [False], f"candidates {cands}")
    need("Your own library, before you follow anyone." in app.texts(), "the library's first-run view")
    t.guard(app)
    checked = s.check_secrets()
    s.close()
    return (f"new identity without a passphrase at {root.name} (words = szn identity words), name and follow skipped, "
            f"music folder not shared, the rips step skipped (nothing signed); no word in {checked} files")


# ---------------------------------------------------------------------------------------------------------------
# "I already have one"


@failing
def check_setup_words(t):
    seed = seeded(t, "words")
    s = Setup(t, "c")
    s.secrets += [seed["words"], PASS_RESTORED]
    app = s.app
    app.click("setup-have")
    app.wait("the words form", "return !!d.find('recovery-input');")
    root = s.home / "sazanami-root.key"
    need(app.js("return d.find('root-file').text;") == str(root), "the restored file's default")
    need(not app.js("return d.find('setup-make').enabled;"), "Restore is on without words")
    app.fill("recovery-input", " ".join(seed["words"][:23]))
    app.click("setup-make")
    app.wait("the error", "return d.find('setup-error').text !== '';", 30)
    need(app.js("return Backend.state;") == "no-node" and not root.exists(), "something was made from 23 words")
    for w in seed["words"]:
        need(w not in error_text(app).split(), "a word is in the error")
    app.fill("recovery-input", " ".join(seed["words"]))
    app.fill("passphrase", PASS_RESTORED)
    app.fill("passphrase-again", PASS_RESTORED)
    app.click("setup-make")
    s.step("name", 90)
    need(not app.js("return d.findAll('recovery-word').length;"), "words shown for a restored identity")
    need(app.js("return d.find('recovery-input') ? d.find('recovery-input').text : '';") == "", "the words are left in the field")
    key = s.api("/api/status")["identity"]
    need(key == seed["key"], "not the seeded identity")
    ids = s.api("/api/identities")["identities"]
    need([(i["key"], i["state"]) for i in ids] == [(key, "active")], f"identities {ids}")
    need(root.exists() and encrypted(root), "the root key file written back with its passphrase")
    need(words_of(t, root, PASS_RESTORED) == seed["words"], "the restored root key file's words")
    s.skip_to_library("name")
    t.guard(app)

    # Add an identity from its words: the other seed's.
    other = seeded(t, "file")
    s.secrets.append(other["words"])
    open_add(app)
    app.click("setup-have")
    app.wait("the words form", "return !!d.find('recovery-input');")
    root2 = s.home / "sazanami-root-2.key"
    need(app.js("return d.find('root-file').text;") == str(root2), "the second restored file's default")
    app.fill("recovery-input", " ".join(other["words"]))
    app.click("setup-make")
    app.wait("its name", "return !!d.find('identity-name');", 60)
    app.click("setup-skip")
    app.wait("the Identity page", "return App.path === '/identity' && d.findAll('identity').length === 2;", 30)
    ids = s.api("/api/identities")["identities"]
    need([(i["key"], i["state"]) for i in ids] == [(key, "active"), (other["key"], "active")], f"identities {ids}")
    need(root2.exists() and not encrypted(root2) and words_of(t, root2) == other["words"], "the second root key file")
    t.guard(app)
    checked = s.check_secrets()
    s.close()
    return (f"restored from its words (23 words refused first): the seeded identity, active; root key file written "
            f"back with a passphrase; every step skipped; Add an identity from words ({root2.name}, active); no word "
            f"or passphrase in {checked} files")


@failing
def check_setup_file(t):
    seed = seeded(t, "file")
    s = Setup(t, "d")
    s.secrets += [seed["words"], PASS_SEED]
    app = s.app
    before = seed["root"].read_bytes()
    app.click("setup-have")
    seg_pick(app, "have-from", "file")
    app.wait("the file form", "return !d.find('recovery-input');")
    app.fill("root-file", str(seed["root"]))
    app.wait("the passphrase", "return !!d.find('passphrase');")
    app.fill("passphrase", "not the passphrase")
    app.click("setup-make")
    app.wait("the error", "return d.find('setup-error').text !== '';", 60)
    need(app.js("return Backend.state;") == "no-node", f"a node was made with a wrong passphrase: {error_text(app)}")
    app.fill("passphrase", PASS_SEED)
    app.click("setup-make")
    s.step("name", 90)
    key = s.api("/api/status")["identity"]
    need(key == seed["key"], "not the seeded identity")
    ids = s.api("/api/identities")["identities"]
    need([(i["key"], i["state"]) for i in ids] == [(key, "active")], f"identities {ids}")
    need(seed["root"].read_bytes() == before, "the root key file changed")
    need(not list(s.home.rglob("*.key")), f"a key file in the home folder: {list(s.home.rglob('*.key'))}")
    s.skip_to_library("name")
    t.guard(app)

    # Add an identity from its root key file (without a passphrase): the other seed's.
    other = seeded(t, "words")
    s.secrets.append(other["words"])
    open_add(app)
    app.click("setup-have")
    seg_pick(app, "have-from", "file")
    app.wait("the file form", "return !d.find('recovery-input');")
    app.fill("root-file", str(other["root"]))
    app.frame()
    need(not app.has(name="passphrase"), "a passphrase field for a plain root key file")
    app.click("setup-make")
    app.wait("its name", "return !!d.find('identity-name');", 60)
    app.fill("identity-name", "Seed Two")
    app.click("setup-next")
    app.wait("the Identity page", "return App.path === '/identity' && d.findAll('identity').length === 2;", 30)
    ids = s.api("/api/identities")["identities"]
    need([(i["key"], i["state"]) for i in ids] == [(key, "active"), (other["key"], "active")], f"identities {ids}")
    need((s.api(f"/api/profile?as={other['key']}") or {}).get("name") == "Seed Two", "the added identity's name")
    t.guard(app)
    checked = s.check_secrets()
    s.close()
    return (f"from a root key file with a passphrase (a wrong one refused first): the seeded identity, active, the file "
            f"unchanged; every step skipped; Add an identity from a root key file (active, named); no word or "
            f"passphrase in {checked} files")
