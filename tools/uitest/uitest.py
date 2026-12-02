#!/usr/bin/env python3
"""Browser tests of the web UI: a headless Chromium (Playwright) drives bob's real daemon in the world `seed.py`
builds, through every page and the main actions, checks that peer-controlled text stays text, and saves screenshots
of every page in light and dark themes at desktop and phone widths.

    heavy run --mem 10G --label sazanami-d:uitest -- \\
        env PLAYWRIGHT_BROWSERS_PATH=/workspace/sazanami/scratch/d/pw-browsers \\
        /workspace/sazanami/scratch/d/venv/bin/python -I tools/uitest/uitest.py \\
        --bin $CARGO_TARGET_DIR/release --data ~/.cache/sazanami/d/ui \\
        --scratch /workspace/sazanami/scratch/d/ui --shots /workspace/sazanami/scratch/d/shots

`--data` holds the node data folders (local disk), `--scratch` the generated releases and downloads, `--shots` the
screenshots (`NN-page-theme-width.png`). The seed runs with the system `python3` (it needs Pillow); Playwright runs
in this interpreter. `--ui DIR` serves `app.js` and `style.css` from DIR instead of the binary (for work on the
page without a rebuild). Every node is stopped at the end, also on failure.
"""

import argparse
import json
import os
import random
import re
import subprocess
import sys
import time
import traceback
import urllib.error
import urllib.request
import zlib
from pathlib import Path

from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
SEED = HERE / "seed.py"
T0 = time.time()

CSP = ("default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; "
       "object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'")
VIEWS = [("light", "desktop"), ("dark", "desktop"), ("light", "narrow"), ("dark", "narrow")]
SIZES = {"desktop": (1280, 900), "narrow": (390, 844)}


def log(msg):
    print(f"[{time.time() - T0:7.1f}s] {msg}", flush=True)


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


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
    """bob's local API with the bearer token (as the CLI uses it)."""

    def __init__(self, node):
        self.base = node["api"]
        self.token = Path(node["token_file"]).read_text().strip()

    def raw(self, path, body=None, auth=True):
        req = urllib.request.Request(self.base + path, method="POST" if body is not None else "GET")
        if auth:
            req.add_header("Authorization", f"Bearer {self.token}")
        if body is not None:
            req.add_header("Content-Type", "application/json")
            req.data = json.dumps(body).encode()
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
        except urllib.error.HTTPError as e:
            return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()

    def __call__(self, path, body=None):
        status, _, data = self.raw(path, body)
        need(status == 200, f"{path}: {status} {data[:300]!r}")
        return json.loads(data)


class Ui:
    def __init__(self, a, st, pw):
        self.a = a
        self.st = st
        self.bob = st["nodes"]["bob"]
        self.base = self.bob["api"]
        self.api = Api(self.bob)
        self.shots = a.shots
        self.n = 0
        self.problems = []  # console errors, page errors, JS dialogs
        self.overflow = []
        self.browser = pw.chromium.launch()
        self.ctx = self.browser.new_context(viewport={"width": 1280, "height": 900})
        if a.ui:
            self.serve_from(self.ctx, a.ui)
        self.pg = self.watch(self.ctx.new_page())

    # ---- plumbing ----

    def serve_from(self, ctx, folder):
        for name, mime in (("app.js", "text/javascript"), ("style.css", "text/css")):
            path = str(Path(folder) / name)
            ctx.route(f"**/ui/{name}", self.fulfil(path, mime))

    @staticmethod
    def fulfil(path, mime):
        return lambda route: route.fulfill(path=path, content_type=mime)

    def watch(self, pg):
        def console(m):
            if m.type == "error" and "Failed to load resource" not in m.text:
                self.problems.append(f"console: {m.text}")
            if "Content Security Policy" in m.text or "Refused to" in m.text:
                self.problems.append(f"CSP: {m.text}")

        pg.on("console", console)
        pg.on("pageerror", lambda e: self.problems.append(f"page error: {e}"))

        def dialog(d):
            self.problems.append(f"JS dialog ({d.type}): {d.message}")
            d.dismiss()

        pg.on("dialog", dialog)
        return pg

    def go(self, hash_, wait=None):
        """Opens `#<hash_>` and waits until the app rendered it (and `wait`, a selector, if given)."""
        path = hash_.split("?")[0]
        self.pg.evaluate("document.getElementById('main') && delete document.getElementById('main').dataset.route")
        if self.pg.url.split("#", 1)[-1] == hash_ and "#" in self.pg.url:
            self.pg.reload()
        elif not self.pg.url.startswith(self.base):
            self.pg.goto(f"{self.base}/#{hash_}")
        else:
            self.pg.evaluate("h => { location.hash = h; }", hash_)
        self.pg.wait_for_selector(f'main[data-route="{path}"]', state="attached")
        self.no_error()
        if wait:
            self.pg.wait_for_selector(wait)
        self.guard()

    def rendered(self):
        """Waits for the next render of the current route (after an action that refreshes the page)."""
        self.pg.wait_for_function("() => document.getElementById('main').dataset.route !== undefined")

    def no_error(self):
        errs = self.pg.locator("main .msg.error")
        if errs.count():
            raise Fail(f"error shown on {self.pg.url}: {errs.first.inner_text()}")

    def guard(self):
        """Nothing peer-controlled became markup: no injected element, attribute, script or URL."""
        r = self.pg.evaluate("""() => {
            const all = [...document.querySelectorAll('*')];
            return {
              pwned: window.__pwned === undefined ? null : String(window.__pwned),
              scripts: document.scripts.length,
              foreign: document.querySelectorAll('svg, iframe, object, embed, frame, base, meta[http-equiv], main img[src="x"]').length,
              handlers: all.filter((e) => [...e.attributes].some((a) => a.name.toLowerCase().startsWith('on'))).length,
              badurl: all.filter((e) => ['href', 'src', 'action', 'formaction'].some((k) => {
                const v = e.getAttribute(k);
                return v !== null && !/^(#\\/|\\/api\\/image\\/[0-9a-f]{64}$|\\/ui\\/(icon\\.png|style\\.css|app\\.js)$)/.test(v);
              })).map((e) => e.outerHTML.slice(0, 120)),
              styled: all.filter((e) => (e.getAttribute('style') || '').trim() && e.className !== 'pop').map((e) => e.outerHTML.slice(0, 120)),
            };
        }""")
        need(r["pwned"] is None, f"window.__pwned = {r['pwned']} on {self.pg.url}")
        need(r["scripts"] == 1, f"{r['scripts']} scripts on {self.pg.url}")
        need(r["foreign"] == 0, f"{r['foreign']} injected elements on {self.pg.url}")
        need(r["handlers"] == 0, f"{r['handlers']} elements with on* attributes on {self.pg.url}")
        need(not r["badurl"], f"unexpected URLs on {self.pg.url}: {r['badurl']}")
        need(not r["styled"], f"style attributes on {self.pg.url}: {r['styled']}")
        need(not self.problems, f"browser problems: {self.problems}")

    def shoot(self, name, views=VIEWS, settle=250, full=True, prepare=None):
        """Screenshots of the current page in each theme and width (the whole page, or the window for dialogs and
        popovers); checks the page never scrolls sideways. `prepare` runs after each resize."""
        self.n += 1
        pg = self.pg
        pg.mouse.move(0, 0)
        pg.evaluate("() => { const a = document.activeElement; if (a && a !== document.body && !a.closest('dialog')) a.blur(); }")
        for scheme, size in views:
            w, h = SIZES[size]
            pg.set_viewport_size({"width": w, "height": h})
            pg.emulate_media(color_scheme=scheme)
            pg.wait_for_timeout(settle)
            sw = pg.evaluate("window.scrollTo(0, 0), document.documentElement.scrollWidth")
            if sw > w:
                self.overflow.append(f"{name} {size}: page {sw}px wide in a {w}px window")
            if prepare:
                prepare()
                pg.mouse.move(0, 0)
            pg.screenshot(path=str(self.shots / f"{self.n:02d}-{name}-{scheme}-{size}.png"), full_page=full)
        pg.set_viewport_size({"width": 1280, "height": 900})
        pg.emulate_media(color_scheme="light")
        pg.wait_for_timeout(100)

    def text(self, sel):
        return self.pg.locator(sel).first.evaluate("e => e.textContent")

    def texts(self, sel):
        return self.pg.locator(sel).evaluate_all("els => els.map((e) => e.textContent)")

    def click(self, sel):
        self.pg.locator(sel).first.click()

    def dialog_button(self, label):
        self.pg.locator("dialog .buttons button", has_text=label).first.click()


# ---------------------------------------------------------------------------------------------------------------


def check_headers(ui):
    """Headers of the page, the script, the API and images; the gate pages without a session."""
    st, hd, body = ui.api.raw("/", auth=False)
    need(st == 401 and b"szn ui" in body, f"/ without a session: {st}")
    for path, auth in (("/", True), ("/ui/app.js", False), ("/ui/style.css", False), ("/api/status", True),
                       ("/api/status", False), ("/api/nothing", True)):
        st, hd, _ = ui.api.raw(path, auth=auth)
        h = hd
        need(h.get("content-security-policy") == CSP, f"{path}: CSP {h.get('content-security-policy')!r}")
        need(h.get("x-content-type-options") == "nosniff", f"{path}: no nosniff")
        need("access-control-allow-origin" not in h, f"{path}: CORS header")
    st, hd, _ = ui.api.raw("/ui/app.js", auth=False)
    need(hd.get("content-type", "").startswith("text/javascript"), f"app.js type {hd.get('content-type')}")
    # A wrong Host is refused.
    req = urllib.request.Request(ui.base + "/api/status", headers={"Host": "evil.example", "Authorization": f"Bearer {ui.api.token}"})
    try:
        urllib.request.urlopen(req, timeout=10)
        raise Fail("a request with a foreign Host was served")
    except urllib.error.HTTPError as e:
        need(e.code == 421, f"foreign Host: {e.code}")
    # Writes need JSON.
    req = urllib.request.Request(ui.base + "/api/follow", data=b"key=x", method="POST",
                                 headers={"Content-Type": "application/x-www-form-urlencoded",
                                          "Authorization": f"Bearer {ui.api.token}"})
    try:
        urllib.request.urlopen(req, timeout=10)
        raise Fail("a form-encoded write was accepted")
    except urllib.error.HTTPError as e:
        need(e.code == 415, f"form-encoded write: {e.code}")
    return "headers: CSP and nosniff on page, assets and API answers; foreign Host 421; form write 415; no CORS"


def check_gate(ui, login_url):
    """Without a session, `/` says how to log in; a login link works once; the session cookie is strict."""
    ctx = ui.browser.new_context(viewport={"width": 1280, "height": 900})
    pg = ui.watch(ctx.new_page())
    r = pg.goto(ui.base + "/")
    need(r.status == 401, f"/ without a session: {r.status}")
    need("Run szn ui for a login link." in pg.inner_text("main"), "gate text")
    need(r.headers.get("content-security-policy") == CSP, "gate CSP")
    old = ui.pg
    ui.pg = pg
    ui.shoot("gate", views=[("light", "desktop"), ("dark", "narrow")])
    r = pg.goto(login_url)
    need(r.status == 200 and pg.url.startswith(ui.base + "/"), f"login: {r.status} {pg.url}")
    cookies = ctx.cookies()
    need(any(c["name"] == "szn_session" and c["sameSite"] == "Strict" and c["httpOnly"] for c in cookies),
         f"session cookie: {cookies}")
    ctx2 = ui.browser.new_context()
    pg2 = ctx2.new_page()
    r = pg2.goto(login_url)
    need(r.status == 403 and "used already or has expired" in pg2.inner_text("main"), f"used link: {r.status}")
    ui.pg = pg2
    ui.shoot("login-used", views=[("light", "desktop")])
    ctx2.close()
    ui.pg = old
    ui.ctx.add_cookies([c for c in cookies if c["name"] == "szn_session"])
    ctx.close()
    ui.pg.goto(ui.base + "/#/")
    return "gate: 401 page without a session; login link sets an HttpOnly SameSite=Strict cookie and works once (403 after)"


def check_first_run(ui):
    st = ui.st
    ui.go("/", "#candidates")
    need(ui.pg.locator("main .lead").inner_text() == "Your own library, before you follow anyone.", "first-run line")
    need("Morning Static" in ui.texts(".grid .card .t"), "own release on the first-run view")
    erin_dir = str(Path(st["paths"]["erin_copies"][0]).parent)
    row = ui.pg.locator("#candidates > li", has_text=erin_dir).first
    need(row.count() == 1, f"candidate {erin_dir} missing")
    row.locator("button", has_text="Look up").click()
    ui.pg.wait_for_function("(dir) => [...document.querySelectorAll('#candidates > li')].some((li) => li.textContent.includes(dir) && li.textContent.includes('Quiet Harbour'))", arg=erin_dir)
    ui.guard()
    ui.shoot("first-run")
    return "first run: own release and candidates listed; Look up found erin's Quiet Harbour for the renamed copy"


def check_import(ui):
    """Import review of the rip in the unshared library folder: drop and undo, sign, the share question: Share."""
    st = ui.st
    my_rip = st["paths"]["my_rip"]
    ui.go("/", "#candidates")
    row = ui.pg.locator("#candidates > li", has_text=my_rip).first
    row.locator("button", has_text="Import").click()
    ui.pg.wait_for_url(re.compile(r".*#/import/\d+$"))
    iid = ui.pg.url.rsplit("/", 1)[1]
    ui.pg.wait_for_selector("main button.primary:has-text('Sign')", timeout=60000)
    ui.no_error()
    ui.guard()
    need(ui.pg.locator("main .lead").inner_text() == "The record you are about to sign, as read from your files.",
         "import line")
    inbox = st["paths"]["bob_inbox"]
    warn = ui.pg.locator("main .msg.warn").inner_text()
    need(warn == f"The library folder {inbox} is not shared: others cannot download this release.", f"warning: {warn}")
    # Drop the notes file, then undo.
    tr = ui.pg.locator("main tr", has_text="rip notes.txt").first
    tr.locator("button", has_text="Drop").click()
    ui.pg.wait_for_selector("main tr.dropped:has-text('rip notes.txt')")
    v = ui.api(f"/api/import/{iid}")
    need(any(f["path"] == "rip notes.txt" and f["dropped"] for f in v["files"]), "drop not applied")
    # Open the log text at a finding, if one points into it.
    links = ui.pg.locator("main section li button.link")
    if links.count():
        links.first.click()
        ui.pg.wait_for_selector("main pre.text .hl")
    else:
        ui.pg.locator("main tr", has_text=".log").first.locator("button", has_text="View").click()
        ui.pg.wait_for_selector("main pre.text")
    ui.shoot("import-review")
    tr = ui.pg.locator("main tr.dropped", has_text="rip notes.txt").first
    tr.locator("button", has_text="Undo").click()
    ui.pg.wait_for_selector("main tr:not(.dropped):has-text('rip notes.txt')")
    # Sign: the share question names the folder.
    ui.click("main button.primary:has-text('Sign')")
    ui.pg.wait_for_selector("dialog[open]")
    q = ui.pg.locator("dialog h2").inner_text()
    need(q == f"Share the library folder {inbox}?", f"share question: {q}")
    labels = ui.texts("dialog .buttons button")
    need(labels == ["Share", "Don’t share"], f"share buttons: {labels}")
    ui.shoot("share-question", full=False)
    ui.dialog_button("Share")
    ui.pg.wait_for_url(re.compile(r".*#/release/[0-9a-f]{64}$"), timeout=60000)
    entry = ui.pg.url.rsplit("/", 1)[1]
    ui.pg.wait_for_selector("main .release-head h1")
    ui.guard()
    folders = ui.api("/api/library")["folders"]
    need(any(f["path"] == inbox and f["shared"] for f in folders), "inbox not shared after Share")
    need(ui.api(f"/api/show/{entry}")["record"] == entry, "signed record missing")
    return f"import: drop/undo applied, share question '{q}', Share shared the folder, record {entry[:12]} signed"


def check_import_outside(ui):
    """A rip outside every library folder, by path: the share question, Don't share."""
    st = ui.st
    second = st["paths"]["second_rip"]
    ui.go("/files", "main form")
    ui.pg.fill("main input[placeholder='Release folder or ZIP']", second)
    ui.click("main button:has-text('Review')")
    ui.pg.wait_for_url(re.compile(r".*#/import/\d+$"))
    ui.pg.wait_for_selector("main button.primary:has-text('Sign')", timeout=60000)
    ui.no_error()
    warn = ui.pg.locator("main .msg.warn").inner_text()
    need(warn == f"{second} is not in a library folder: others cannot download this release.", f"warning: {warn}")
    ui.click("main button.primary:has-text('Sign')")
    ui.pg.wait_for_selector("dialog[open]")
    q = ui.pg.locator("dialog h2").inner_text()
    need(q == f"Share {second} as a new library folder?", f"share question: {q}")
    # Escape leaves the review as it was.
    ui.pg.keyboard.press("Escape")
    ui.pg.wait_for_selector("dialog", state="detached")
    need(ui.pg.url.split("#")[1].startswith("/import/"), "Escape signed anyway")
    ui.click("main button.primary:has-text('Sign')")
    ui.pg.wait_for_selector("dialog[open]")
    ui.dialog_button("Don’t share")
    ui.pg.wait_for_url(re.compile(r".*#/release/[0-9a-f]{64}$"), timeout=60000)
    folders = ui.api("/api/library")["folders"]
    need(not any(f["path"] == second for f in folders), "Don't share added the folder")
    return f"import outside the library: '{q}', Escape kept the review, Don't share signed without adding the folder"


def check_import_hostile(ui):
    """Review (not sign) alice's hostile folder: file names, findings and texts stay text; Discard."""
    st = ui.st
    ui.go("/files", "main form")
    ui.pg.fill("main input[placeholder='Release folder or ZIP']", st["paths"]["hostile"])
    ui.click("main button:has-text('Review')")
    ui.pg.wait_for_url(re.compile(r".*#/import/\d+$"))
    ui.pg.wait_for_selector("main button.primary:has-text('Sign')", timeout=60000)
    ui.no_error()
    h = st["hostile_by_field"]
    need(ui.text("main section.panel h2") == h["album"], "hostile album in the review")
    paths = ui.texts("main td.p")
    for mapped in st["hostile_import"]["mapped_names"].values():
        need(mapped in paths, f"{mapped!r} not listed: {paths}")
    for b in ui.pg.locator("main td.act button", has_text="View").all():
        b.click()
    ui.pg.wait_for_timeout(200)
    shown = "\n".join(ui.texts("main pre.text"))
    for k in ("log_line", "cue_line"):
        need(h[k] in shown, f"{k} not shown as text")
    ui.guard()
    ui.shoot("import-hostile", views=[("light", "desktop"), ("dark", "narrow")])
    ui.click("main button:has-text('Discard')")
    ui.pg.wait_for_selector("dialog[open]")
    ui.dialog_button("Discard")
    ui.pg.wait_for_url(re.compile(r".*#/files$"))
    return "hostile review: album, mapped file names, log and cue lines shown as text; discarded"


def check_follow(ui):
    st = ui.st
    for who in ("alice", "carol"):
        ui.go("/following", "main form input")
        ui.pg.fill("main form input", st["nodes"][who]["link"])
        ui.click("main form button[type=submit]")
        ui.pg.wait_for_url(re.compile(r".*#/key/szn1.*"))
        ui.pg.wait_for_selector("main button:has-text('Unfollow')")
    harbor = st["records"]["harbor_alice"]["entry"]
    wait_for("alice's records on bob", lambda: any(r["record"] == harbor or r["version"] == st["records"]["harbor_alice"]["version"]
                                                     for r in ui.api("/api/releases?limit=500")["releases"]), 90, 1)
    wait_for("carol's notes on bob", lambda: len(ui.api(f"/api/show/{harbor}")["notes"]) >= 5, 90, 1)
    ui.go("/following", "main ul.plain li.item")
    keys = [f["key"] for f in ui.api("/api/follows")["following"]]
    need(keys == [st["nodes"]["alice"]["key"], st["nodes"]["carol"]["key"]], f"order {keys}")
    ui.pg.locator("main li.item").first.locator("button[aria-label='Move down']").click()
    wait_for("the new order", lambda: [f["key"] for f in ui.api("/api/follows")["following"]] == keys[::-1], 10)
    ui.pg.wait_for_function("(name) => document.querySelector('main li.item bdi').textContent === name",
                            arg=st["hostile_by_field"]["carol_name"])
    ui.guard()
    ui.shoot("following")
    ui.pg.locator("main li.item").first.locator("button[aria-label='Move down']").click()
    wait_for("the old order", lambda: [f["key"] for f in ui.api("/api/follows")["following"]] == keys, 10)
    return "follow: alice and carol by link; priority order moved down and back (checked in /api/follows)"


def noise_png(w, h, seed):
    """A PNG of noise (it does not compress)."""
    rng = random.Random(seed)
    raw = b"".join(b"\x00" + rng.randbytes(w * 3) for _ in range(h))

    def chunk(kind, data):
        return len(data).to_bytes(4, "big") + kind + data + zlib.crc32(kind + data).to_bytes(4, "big")

    ihdr = w.to_bytes(4, "big") + h.to_bytes(4, "big") + bytes([8, 2, 0, 0, 0])
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def quota_text(q):
    """What the page shows of a quota (quotaText in app.js)."""
    def size(n):
        units, x, k = ["B", "KB", "MB", "GB", "TB"], n, 0
        while x >= 1000 and k < len(units) - 1:
            x /= 1000
            k += 1
        return f"{n} B" if k == 0 else f"{x:.{1 if x < 10 else 0}f} {units[k]}".replace(".0 ", " ")

    if q["measure"] == "entries":
        return f"{q['used']:,} of {q['of']:,} entries"
    if q["measure"] == "per_day":
        return f"{q['used']:,} of {q['of']:,} entries in one day"
    return f"{size(q['used'])} of {size(q['of'])}"


def check_quota(ui):
    """Feed quotas: alice (followed) over a limit of half her small blobs, dave (trusted through carol) near a limit
    his blobs fill to 90 % (after he sets a 236 KB avatar): the warnings with what is used and the limit, and the
    Double the limit buttons, on Following and on dave's page; each button doubles the limit; then the defaults."""
    st = ui.st
    alice, dave = st["nodes"]["alice"], st["nodes"]["dave"]
    avatar = Path(ui.a.scratch) / "quota-avatar.png"
    avatar.write_bytes(noise_png(280, 280, 77))
    Api(dave)("/api/profile", {"avatar": str(avatar)})

    def quota_of(key):
        f = ui.api("/api/follows")
        return next((a.get("quota") for a in f["following"] + f["trusted"] if a["key"] == key), None)

    def dave_in():
        ui.api("/api/sync", {})
        q = quota_of(dave["key"])
        return q and q["blob_bytes"] > avatar.stat().st_size and q

    q = wait_for("dave's new profile on bob", dave_in, 90, 1)
    lim = max(-(-q["blob_bytes"] * 10 // 9), 50_000 * q["busiest_day"] + 1)
    need(q["blob_bytes"] * 5 >= lim * 4, f"dave's small blobs ({q['blob_bytes']} bytes) cannot be near a limit")
    ui.api("/api/limit", {"key": dave["key"], "limit": lim})
    qa = quota_of(alice["key"])
    ui.api("/api/limit", {"key": alice["key"], "limit": qa["blob_bytes"] // 2})
    qa, qd = quota_of(alice["key"]), quota_of(dave["key"])
    need(qa["level"] == "over" and qd["level"] == "near" and qd["measure"] == "blob_bytes", f"levels {qa} {qd}")

    def warning(scope):
        row = scope.locator(".row.quota")
        return row.locator(".badge").first.text_content(), row.locator("span.small").first.text_content()

    ui.go("/following", "main .row.quota")
    fp = next(a["fp"] for a in ui.api("/api/follows")["following"] if a["key"] == alice["key"])
    item = ui.pg.locator("main li.item", has_text=fp)
    need(warning(item) == ("over quota", quota_text(qa)), f"alice's warning {warning(item)}")
    trusted = ui.pg.locator("main section li:not(.item)").filter(has=ui.pg.locator(".row.quota"))
    need(trusted.count() == 1 and warning(trusted) == ("near quota", quota_text(qd)),
         f"dave's warning: {trusted.count()} rows")
    ui.guard()
    ui.shoot("following-quota")
    before = qa["limit"]
    item.locator("button:has-text('Double the limit')").click()
    wait_for("alice's limit doubled", lambda: quota_of(alice["key"])["limit"] == 2 * before, 10)
    qa = quota_of(alice["key"])
    wait_for("the page with the new limit", lambda: warning(item) == ("over quota", quota_text(qa)), 10)

    ui.go(f"/key/{dave['key']}", "main .facts .row.quota")
    need(warning(ui.pg.locator("main .facts")) == ("near quota", quota_text(qd)), "dave's page")
    ui.guard()
    ui.shoot("key-quota", views=[("light", "desktop"), ("dark", "narrow")])
    ui.click("main .facts button:has-text('Double the limit')")
    wait_for("dave's limit doubled", lambda: quota_of(dave["key"])["limit"] == 2 * lim, 10)
    ui.pg.wait_for_selector("main .facts .row.quota", state="detached")
    for k in (alice["key"], dave["key"]):
        ui.api("/api/limit", {"key": k, "limit": "default"})
    ui.go("/following", "main li.item")
    need(ui.pg.locator("main .row.quota").count() == 0, "a warning after the defaults")
    need(not any(q["custom"] for q in (quota_of(alice["key"]), quota_of(dave["key"]))), "limits not back")
    return (f"quota: alice over ({quota_text(qa)} after Double the limit), dave near ({quota_text(qd)}), each "
            f"button doubled the limit (checked in /api/follows); defaults back, no warning")


def check_library(ui):
    ui.go("/", "main .grid .card")
    titles = ui.texts("main .grid .card .t")
    need("Harbor Lights" in titles and "Collected Tides" in titles, f"library: {titles}")
    need(ui.st["hostile_by_field"]["album"] in titles, "hostile title not shown as text in the library")
    ui.shoot("library")
    ui.click("main .seg button:has-text('In your folders')")
    ui.pg.wait_for_selector("main .seg button.on:has-text('In your folders')")
    ui.pg.wait_for_selector("main .grid .card")
    held = ui.texts("main .grid .card .t")
    need("Morning Static" in held and "Harbor Lights" not in held, f"held: {held}")
    ui.click("main .seg button:has-text('Newest')")
    ui.pg.wait_for_selector("main .seg button.on:has-text('Newest')")
    ui.guard()
    ui.go("/", "main .grid .card")
    return f"library: {len(titles)} releases; In your folders: {len(held)}"


def check_search(ui):
    ui.go("/", "main .grid")
    ui.pg.fill("#q", "Harbo")
    ui.pg.press("#q", "Enter")
    ui.pg.wait_for_url(re.compile(r".*#/search\?q=Harbo$"))
    ui.pg.wait_for_selector("main[data-route='/search'] .grid .card")
    titles = ui.texts("main .grid .card .t")
    need(titles.count("Harbor Lights") == 2 and "Quiet Harbour" in titles, f"search: {titles}")
    ui.guard()
    ui.shoot("search")
    return f"search 'Harbo': {titles}"


def check_release(ui):
    st = ui.st
    rec = st["records"]["harbor_alice"]
    ui.go(f"/release/{rec['entry']}", "main .version")
    vs = ui.pg.locator("main .version")
    need(vs.count() == 2, f"{vs.count()} versions")
    need("preferred" in vs.nth(0).inner_text() and "bad rip" in vs.nth(1).inner_text(), "version flags")
    reasons = ui.texts("main .version .reasons li")
    need(any(r.startswith("preferred by ") for r in reasons), f"reasons {reasons}")
    corr = ui.texts("main section:has(h2:text('Suggested corrections')) tbody tr")
    need(any(st["retitled_track"]["suggested"] in r for r in corr), f"corrections {corr}")
    need(ui.pg.locator("main .note").count() == 5, "notes")
    need("Collected Tides" in "".join(ui.texts("main section:has(h2:text('Also on')) a")), "also on")
    # Terms explain themselves.
    ui.pg.locator("main .facts button.term", has_text="Version").click()
    pop = ui.pg.locator(".pop")
    need(pop.count() == 1 and "identified by hashes of the audio" in pop.inner_text(), "version popover")
    def show_term():
        if not ui.pg.locator(".pop").count():
            ui.pg.locator("main .facts button.term", has_text="Version").click()
    ui.shoot("term", views=[("light", "desktop"), ("dark", "narrow")], full=False, prepare=show_term)
    ui.pg.keyboard.press("Escape")
    need(ui.pg.locator(".pop").count() == 0, "Escape keeps the popover")
    # Fetch the cover and scans.
    ui.click("main button:has-text('Fetch pictures')")
    ui.pg.wait_for_selector("main .scans img", timeout=60000)
    ui.no_error()
    cover = st["blobs"]["harbor_alice"]["Cover.jpg"]
    ui.pg.wait_for_function("(b) => { const i = document.querySelector('.release-head img.cover'); return i && i.getAttribute('src') === '/api/image/' + b && i.complete && i.naturalWidth > 0; }", arg=cover)
    stt, hd, body = ui.api.raw(f"/api/image/{cover}")
    need(stt == 200 and hd.get("content-type") == "image/jpeg" and body[:3] == b"\xff\xd8\xff", f"cover: {stt} {hd.get('content-type')}")
    ui.pg.locator("main tr", has_text=".cue").first.locator("button", has_text="View").click()
    ui.pg.wait_for_selector("main pre.text")
    ui.guard()
    ui.shoot("release")
    return "release: 2 versions (preferred, bad rip), reasons, corrections, 5 notes, also on; pictures fetched; cover JPEG"


def check_log(ui):
    st = ui.st
    ui.go(f"/log/{st['records']['harbor_alice']['entry']}", "main pre.text")
    oks = ui.texts("main td .check-ok")
    need(oks and all(t in ("match", "accurate") for t in oks), f"checks {oks}")
    ui.shoot("log")
    ui.go(f"/log/{st['records']['hostile']['entry']}", "main pre.text")
    need(st["hostile_by_field"]["log_line"] in ui.text("main pre.text"), "hostile log line")
    ui.guard()
    return f"log: {len(oks)} checks match; hostile log text shown as text"


def check_hostile_release(ui):
    st = ui.st
    h = st["hostile_by_field"]
    rec = st["records"]["hostile"]
    ui.go(f"/release/{rec['entry']}", "main .release-head h1")
    need(ui.text("main .release-head h1") == h["album"], "album")
    need(ui.text("main .release-head .artist") == h["artist"], "artist")
    tracks = ui.texts("main table.tracks tbody td:nth-child(2)")
    need(h["track1"] in tracks and h["track2"] in tracks, f"tracks {tracks}")
    ui.click("main button:has-text('Fetch pictures')")
    ui.pg.wait_for_selector("main .scans img", timeout=60000)
    ui.pg.wait_for_timeout(300)
    # The cover's bytes are HTML: refused as an image, a placeholder shows.
    fake = st["blobs"]["hostile"]["folder.png"]
    stt, hd, body = ui.api.raw(f"/api/image/{fake}")
    need(stt == 415 and not hd.get("content-type", "").startswith("text/html"), f"fake PNG: {stt} {hd.get('content-type')}")
    ui.pg.wait_for_selector(".release-head .art .ph")
    for name in ("Tag Soup.m3u", "rip.cue"):
        ui.pg.locator("main tr", has_text=name).first.locator("button", has_text="View").click()
    notes = [p for p in st["hostile_import"]["mapped_names"].values() if p.endswith(".txt")][0]
    ui.pg.locator("main tr", has_text=notes).first.locator("button", has_text="View").click()
    ui.pg.wait_for_timeout(300)
    shown = "\n".join(ui.texts("main pre.text"))
    need(h["m3u_line"] in shown and h["cue_line"] in shown and "<b>bold</b>" in shown, "texts")
    # A hostile note of bob's own, then retracted.
    evil = '<img src=x onerror="window.__pwned=9"><a href="javascript:alert(7)">x</a>'
    ui.pg.fill("main form textarea", evil)
    ui.click("main form button:has-text('Publish')")
    ui.pg.wait_for_function("(t) => [...document.querySelectorAll('main .note .text')].some((e) => e.textContent === t)", arg=evil)
    ui.guard()
    ui.shoot("release-hostile")
    note = ui.pg.locator("main .note", has_text="window.__pwned=9").first
    note.locator("button", has_text="Retract").click()
    ui.pg.wait_for_selector("dialog[open]")
    ui.dialog_button("Retract")
    ui.pg.wait_for_function("() => ![...document.querySelectorAll('main .note .text')].some((e) => e.textContent.includes('__pwned=9'))")
    ui.guard()
    return "hostile release: names, RTL/zalgo/emoji title, cue/m3u/txt shown as text; fake PNG refused (415); own hostile note shown as text and retracted"


def check_curator(ui):
    st = ui.st
    h = st["hostile_by_field"]
    ui.go(f"/key/{st['nodes']['carol']['key']}", "main h1")
    need(ui.text("main h1") == h["carol_name"], "carol's name")
    about = ui.pg.locator("main p.text")
    need(about.evaluate("e => e.textContent") == h["carol_about"] and about.locator("a").count() == 0, "about as text")
    ui.guard()
    ui.shoot("key-curator")
    return "curator page: hostile name and about shown as text; the URL in it is not a link"


def check_second_identity(ui):
    st = ui.st
    night = st["night_choir"]["key"]
    erin = st["nodes"]["erin"]["key"]
    ui.go("/identity", "main h2")
    ui.pg.select_option("#as", night)
    ui.pg.wait_for_selector("main button:has-text('Save as Night Choir')")
    ui.pg.fill("main textarea", "Sings at night.")
    ui.click("main button:has-text('Save as Night Choir')")
    wait_for("Night Choir's profile", lambda: (ui.api(f"/api/profile?as={night}") or {}).get("about") == "Sings at night.", 10)
    need((ui.api("/api/profile") or {}).get("about") in (None, ""), "the main identity's profile changed")
    ui.pg.wait_for_selector("main button:has-text('Save as Night Choir')")
    ui.shoot("identity-second", views=[("light", "desktop"), ("dark", "narrow")])
    ui.go(f"/key/{erin}", "main button:has-text('Trust as Night Choir')")
    ui.click("main button:has-text('Trust as Night Choir')")
    ui.pg.wait_for_selector("main button:has-text('Untrust as Night Choir')")
    own = ui.api(f"/api/follows?as={night}")["own"]
    need([a["key"] for a in own["trusts"]] == [erin], f"Night Choir trusts {own['trusts']}")
    need(not ui.api("/api/follows")["own"]["trusts"], "the main identity trusts erin")
    ui.shoot("key-as-second", views=[("light", "desktop"), ("dark", "narrow")])
    ui.click("main button:has-text('Untrust as Night Choir')")
    ui.pg.wait_for_selector("main button:has-text('Trust as Night Choir')")
    ui.pg.select_option("#as", st["nodes"]["bob"]["key"])
    ui.pg.wait_for_selector("main button:has-text('Trust'):not(:has-text(' as '))")
    return "second identity: profile saved and erin trusted (then untrusted) as Night Choir only; back to Bob"


def check_downloads(ui):
    st = ui.st
    out = Path(ui.a.scratch) / "ui-downloads"
    # A small download with choices: one track, no extras, own folder.
    tides = st["records"]["tides"]
    ui.go(f"/release/{tides['entry']}", "main button:has-text('Download')")
    ui.click("main .release-head button:has-text('Download')")
    ui.pg.wait_for_selector("dialog[open] .fields")
    ui.shoot("download-dialog", full=False)
    ui.pg.fill("dialog label:has-text('Save to') input", str(out / "one"))
    ui.pg.locator("dialog select").select_option("none")
    ui.pg.locator("dialog label.check", has_text="All tracks").locator("input").uncheck()
    ui.pg.locator("dialog .tracks input").first.check()
    ui.pg.locator("dialog .buttons button.primary").click()
    ui.pg.wait_for_url(re.compile(r".*#/downloads$"))
    job = wait_for("the Collected Tides download", lambda: next((j for j in ui.api("/api/downloads")["downloads"]
                                                                 if j.get("record") == tides["entry"] and j["state"] == "done"), None), 120, 1)
    need(job["chosen"] == ["1.1"] and job["extras"] == "none", f"job choices {job['chosen']} {job['extras']}")
    files = [p for p in (out / "one").rglob("*") if p.is_file()]
    need(len(files) == 1 and files[0].suffix == ".flac", f"written: {files}")
    # A ZIP, as published.
    harbor = st["records"]["harbor_alice"]
    ui.go(f"/release/{harbor['entry']}", "main button:has-text('Download')")
    ui.click("main .release-head button:has-text('Download')")
    ui.pg.wait_for_selector("dialog[open] .fields")
    ui.pg.fill("dialog label:has-text('Save to') input", str(out / "zip"))
    ui.pg.locator("dialog label.check", has_text="One ZIP").locator("input").check()
    need(ui.pg.locator("dialog select").is_disabled(), "ZIP leaves extras enabled")
    ui.pg.locator("dialog .buttons button.primary").click()
    ui.pg.wait_for_url(re.compile(r".*#/downloads$"))
    wait_for("the ZIP", lambda: next((j for j in ui.api("/api/downloads")["downloads"]
                                      if j.get("record") == harbor["entry"] and j["state"] == "done"), None), 120, 1)
    zips = list((out / "zip").rglob("*.zip"))
    need(len(zips) == 1, f"zip: {zips}")
    # A slow download from carol, cancelled.
    long = st["records"]["long"]
    ui.go(f"/release/{long['entry']}", "main button:has-text('Download')")
    ui.click("main .release-head button:has-text('Download')")
    ui.pg.wait_for_selector("dialog[open] .fields")
    ui.pg.fill("dialog label:has-text('Save to') input", str(out / "long"))
    ui.pg.locator("dialog .buttons button.primary").click()
    ui.pg.wait_for_url(re.compile(r".*#/downloads$"))
    wait_for("progress", lambda: any(j.get("record") == long["entry"] and j["state"] == "running" and j.get("bytes_done", 0) > 0
                                     for j in ui.api("/api/downloads")["downloads"]), 60, 0.5)
    ui.pg.wait_for_selector("main .dl progress")
    ui.pg.wait_for_timeout(1200)
    ui.shoot("downloads", settle=150)
    ui.pg.locator("main .dl", has_text="Long Crossing").first.locator("button", has_text="Cancel").click()
    ui.pg.wait_for_selector("dialog[open]")
    labels = ui.texts("dialog .buttons button")
    need(labels == ["Cancel download", "Keep downloading"], f"cancel buttons {labels}")
    ui.shoot("cancel-question", views=[("light", "desktop"), ("dark", "narrow")], full=False)
    ui.dialog_button("Cancel download")
    wait_for("the cancel", lambda: any(j.get("record") == long["entry"] and j["state"] == "cancelled"
                                       for j in ui.api("/api/downloads")["downloads"]), 30)
    ui.pg.wait_for_selector("main .dl:has-text('Long Crossing') .badge:text('cancelled')")
    ui.guard()
    ui.shoot("downloads-done", views=[("light", "desktop"), ("dark", "narrow")])
    return "downloads: one track without extras to a chosen folder (1 FLAC); a ZIP as published; a slow one cancelled"


def check_pages(ui):
    """The remaining pages, for screenshots."""
    ui.go("/files", "main #folders li")
    rows = ui.texts("main #folders li")
    folders = ui.api("/api/library")["folders"]
    need(len(rows) == len(folders) and all(any(f["path"] in r for r in rows) for f in folders), f"folders {rows}")
    ui.shoot("files")
    ui.go("/identity", "main .facts")
    ui.shoot("identity")
    ui.go(f"/key/{ui.st['nodes']['erin']['key']}", "main h1")
    ui.shoot("key-unknown", views=[("light", "desktop"), ("dark", "narrow")])
    ui.go("/nowhere", "main .empty")
    # The theme button overrides the system theme and is remembered.
    ui.go("/", "main .grid")
    bg = lambda: ui.pg.evaluate("getComputedStyle(document.body).backgroundColor")  # noqa: E731
    before = bg()
    ui.click("#theme")
    need(ui.pg.evaluate("document.documentElement.dataset.theme") == "dark" and bg() != before, "theme button")
    ui.pg.reload()
    ui.pg.wait_for_selector("main .grid")
    need(ui.pg.evaluate("document.documentElement.dataset.theme") == "dark", "theme not remembered")
    ui.click("#theme")
    need(ui.pg.evaluate("document.documentElement.dataset.theme") in (None, "light"), "theme back")
    return "files, identity, unknown key, unknown route; theme button switches and is remembered"


def run(a):
    data = Path(a.data).expanduser().resolve()
    scratch = Path(a.scratch).resolve()
    a.shots = Path(a.shots).resolve()
    a.shots.mkdir(parents=True, exist_ok=True)
    for old in a.shots.glob("*.png"):
        old.unlink()
    seed = [a.seed_python, "-I", str(SEED), "--bin", str(a.bin), "--data", str(data), "--scratch", str(scratch),
            "--keep"]
    if a.port:
        seed += ["--bob-port", str(a.port)]
    log("seeding")
    r = subprocess.run(seed, capture_output=True, text=True)
    if r.returncode != 0:
        print(r.stdout[-4000:], r.stderr[-4000:])
        raise Fail("seed failed")
    st = json.loads((data / "state.json").read_text())
    log(f"seeded in {st['setup_seconds']} s; bob at {st['nodes']['bob']['api']}")
    results = []
    try:
        with sync_playwright() as pw:
            ui = Ui(a, st, pw)
            steps = [
                lambda: check_headers(ui),
                lambda: check_gate(ui, st["bob_ui_url"]),
                lambda: check_first_run(ui),
                lambda: check_import(ui),
                lambda: check_import_outside(ui),
                lambda: check_import_hostile(ui),
                lambda: check_follow(ui),
                lambda: check_quota(ui),
                lambda: check_library(ui),
                lambda: check_search(ui),
                lambda: check_release(ui),
                lambda: check_log(ui),
                lambda: check_hostile_release(ui),
                lambda: check_curator(ui),
                lambda: check_second_identity(ui),
                lambda: check_downloads(ui),
                lambda: check_pages(ui),
            ]
            for step in steps:
                try:
                    msg = step()
                    log(f"ok: {msg}")
                    results.append(("ok", msg))
                except Exception as e:
                    ui.pg.screenshot(path=str(a.shots / f"fail-{len(results):02d}.png"), full_page=True)
                    log(f"FAILED: {e}")
                    traceback.print_exc()
                    results.append(("FAILED", str(e)))
                    if not a.go_on:
                        break
            if ui.overflow:
                log("wider than the window: " + "; ".join(ui.overflow))
                results.append(("FAILED", "horizontal overflow: " + "; ".join(ui.overflow)))
            ui.browser.close()
    finally:
        if not a.keep:
            subprocess.run([a.seed_python, "-I", str(SEED), "--stop", "--data", str(data)], capture_output=True)
            log("nodes stopped")
    bad = [m for s, m in results if s != "ok"]
    log(f"{len(results) - len(bad)} passed, {len(bad)} failed; screenshots in {a.shots} ({len(list(a.shots.glob('*.png')))})")
    return 1 if bad else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", type=Path, required=True, help="folder with the szn and szn-fixtures binaries")
    ap.add_argument("--data", type=Path, required=True, help="node data folders (local disk)")
    ap.add_argument("--scratch", type=Path, required=True, help="generated releases and downloads")
    ap.add_argument("--shots", type=Path, required=True, help="screenshot folder (emptied of PNGs first)")
    ap.add_argument("--ui", type=Path, help="serve app.js and style.css from this folder")
    ap.add_argument("--port", type=int, default=0, help="bob's API port")
    ap.add_argument("--keep", action="store_true", help="leave the nodes running (stop with seed.py --stop)")
    ap.add_argument("--go-on", action="store_true", help="run the later steps after a failure")
    ap.add_argument("--seed-python", default="/usr/bin/python3", help="Python for seed.py (needs Pillow)")
    a = ap.parse_args()
    try:
        return run(a)
    except Fail as e:
        log(f"FAILED: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
