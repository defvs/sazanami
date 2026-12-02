"""Checks of the connection, the library (with the first-run view), search, files, keyboard and theme."""

import json
import os
import subprocess
import time
from pathlib import Path

from driver import Fail, need

QT_CONTROL = 0x04000000
QT_ALT = 0x08000000


def js_str(s):
    return json.dumps(s)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    # A zombie is not running.
    try:
        return Path(f"/proc/{pid}/stat").read_text().split()[2] != "Z"
    except OSError:
        return False


def titles(app, grid):
    return app.js(f"const g = d.find({js_str(grid)}); return g ? g.releases.map((r) => r.title) : null;")


def click_in(app, outer_name, match_js, inner_name):
    """Clicks the `inner_name` item inside the `outer_name` item for which `match_js` (with `x` the outer item) is true."""
    ok = app.js(f"""
        const x = d.findAll({js_str(outer_name)}).find((x) => {match_js});
        if (!x) return false;
        const b = d.within(x, {js_str(inner_name)});
        if (!b) return false;
        d.click(b);
        return true;""")
    need(ok, f"no {inner_name} in a {outer_name} where {match_js}")


def tess_node(t):
    """A node of its own (not running), for the connection checks."""
    d = t.data / "tess"
    if not (d / "identities").exists():
        d.mkdir(parents=True, exist_ok=True)
        r = subprocess.run([str(t.bin / "szn"), "--data-dir", str(d), "--json", "init", "--root-key-out", str(d / "root.key")],
                           capture_output=True, text=True, timeout=120)
        need(r.returncode == 0, f"szn init: {r.stderr[-500:]}")
        dl = t.scratch / "tess-dl"
        dl.mkdir(parents=True, exist_ok=True)
        conf = {
            "api_listen": "127.0.0.1:0", "p2p_listen": ["/ip4/127.0.0.1/tcp/0"], "bootstrap": [], "mdns": False,
            "upnp": False, "relay_server": False, "assume_reachable": True, "accuraterip": False,
            "download_dir": str(dl), "rescan_minutes": 0, "watch": False,
            "track_cache_bytes": 64 << 20, "outboard_cache_bytes": 16 << 20,
        }
        (d / "config.toml").write_text("".join(f"{k} = {json.dumps(v)}\n" for k, v in conf.items()))
    return d


def check_connect(t):
    """No node, then a node whose daemon is not running: the app offers to start it, and stops it on quit."""
    d = t.data / "tess"
    d.mkdir(parents=True, exist_ok=True)
    app = t.open(d, "tess")
    app.wait("no node", "return Backend.state === 'no-node';", 20)
    texts = app.texts()
    need("No node in this folder" in texts and str(d) in texts, f"no-node view: {texts}")
    t.guard(app)
    t.shoot("connect-no-node", scales=(1,), app=app)
    tess_node(t)
    app.click("retry")
    app.wait("not running", "return Backend.state === 'not-running';", 20)
    need("The node is not running" in app.texts(), "not-running view")
    t.shoot("connect-not-running", scales=(1,), app=app)
    app.click("start")
    t.connected(app, 120)
    need("Your own library, before you follow anyone." in app.texts(), "the started node's first-run view")
    need(app.js("return Backend.startedHere;"), "startedHere")
    pid = json.loads((d / "api.json").read_text())["pid"]
    need(alive(pid), "the daemon the app started is not running")
    need((d / "daemon.log").exists(), "daemon.log")
    t.guard(app)
    t.close(app)
    end = time.time() + 30
    while alive(pid) and time.time() < end:
        time.sleep(0.2)
    need(not alive(pid), f"the daemon the app started ({pid}) still runs after the app quit")
    return f"no node, not running, Start (daemon {pid} up, then stopped when the app quit)"


def check_login_link(t):
    """A node elsewhere through a `szn ui` login link (the local node is not running); a used link is refused."""
    d = tess_node(t)
    link = t.api("/api/ui/login", {})["url"]
    app = t.open(d, "remote")
    app.wait("not running", "return Backend.state === 'not-running';", 20)
    app.fill("login-link", link)
    app.click("login")
    t.connected(app, 30)
    need(app.js("return Backend.remote;").startswith("127.0.0.1:"), "remote host")
    need(app.has(name="disconnect"), "Disconnect")
    need("Morning Static" in app.texts(), "bob's own release through the link")
    t.guard(app)
    t.shoot("remote", scales=(1,), views=[("light", (1440, 900)), ("dark", (800, 600))], app=app)
    app.click("disconnect")
    app.wait("back to the local node", "return Backend.state === 'not-running';", 20)
    app.fill("login-link", link)
    app.click("login")
    app.wait("refused", "return Backend.state === 'failed';", 20)
    problem = app.js("return Backend.problem;")
    need("used already" in problem, f"reused link: {problem}")
    need(not (d / "api.json").exists() or not alive(json.loads((d / "api.json").read_text())["pid"]),
         "the local daemon was started")
    t.guard(app)
    t.close(app)
    return f"connected to bob through a login link, disconnected; the used link refused ({problem!r})"


def check_first_run(t):
    st, app = t.st, t.app
    app.go("/", "return !!d.find('lookup-all') || d.findAll('candidate').length > 0;")
    texts = app.texts()
    need("Your own library, before you follow anyone." in texts, "first-run line")
    need("Morning Static" in texts, "own release on the first-run view")
    erin_dir = str(Path(st["paths"]["erin_copies"][0]).parent)
    click_in(app, "candidate", f"x.cand.path === {js_str(erin_dir)}", "lookup")
    app.wait("erin's record found", "return d.texts().includes('Quiet Harbour');", 30)
    t.guard()
    t.shoot("first-run", prepare=lambda a: (
        a.wait("candidates", "return d.findAll('candidate').length > 0;"),
        click_in(a, "candidate", f"x.cand.path === {js_str(erin_dir)}", "lookup"),
        a.wait("found", "return d.texts().includes('Quiet Harbour');")))
    return "first run: own release and candidates listed; Look up found erin's Quiet Harbour for the renamed copy"


def check_follow(t):
    """Stand-in until the following page's check exists: bob follows alice and carol through the API."""
    st = t.st
    for who in ("alice", "carol"):
        t.api("/api/follow", {"key": st["nodes"][who]["link"]})
    t.api("/api/sync", {})
    harbor = st["records"]["harbor_alice"]
    deadline = time.time() + 90
    while time.time() < deadline:
        if any(r["version"] == harbor["version"] for r in t.api("/api/releases?limit=500")["releases"]):
            break
        time.sleep(1)
    else:
        raise Fail("alice's records did not arrive")
    return "followed alice and carol through the API"


def check_library(t):
    st, app = t.st, t.app
    app.go("/", "return !!d.find('library-grid');")
    app.wait("cards", "const g = d.find('library-grid'); return g && g.releases.length > 0;")
    names = titles(app, "library-grid")
    need("Harbor Lights" in names and "Collected Tides" in names, f"library: {names}")
    hostile = st["hostile_by_field"]["album"]
    need(hostile in names and hostile in app.texts(), "the hostile title not shown as text in the library")
    t.shoot("library")
    app.click(text="In your folders")
    app.wait("held", "return App.query.held === '1' && !!d.find('library-grid');")
    held = titles(app, "library-grid")
    need("Morning Static" in held and "Harbor Lights" not in held, f"held: {held}")
    app.click(text="Newest")
    app.wait("newest", "return App.query.sort === 'new';")
    t.guard()
    app.go("/")
    return f"library: {len(names)} releases; In your folders: {len(held)}"


def check_search(t):
    app = t.app
    app.go("/", "return !!d.find('library-grid');")
    app.fill("search", "Harbo")
    app.key("Return")
    app.wait("results", "return App.path === '/search' && App.query.q === 'Harbo' && !!d.find('search-grid') && d.find('search-grid').releases.length > 0;")
    names = titles(app, "search-grid")
    need(names.count("Harbor Lights") == 2 and "Quiet Harbour" in names, f"search: {names}")
    need(app.js("return d.win.title;") == "Harbo – Sazanami", "window title")
    t.guard()
    t.shoot("search")
    return f"search 'Harbo': {names}"


def check_files(t):
    app = t.app
    app.go("/files", "return d.findAll('folder').length > 0;")
    folders = t.api("/api/library")["folders"]
    shown = app.js("return d.findAll('folder').map((x) => x.f.path);")
    need(sorted(shown) == sorted(f["path"] for f in folders), f"folders {shown}")
    t.shoot("files")
    # Add a folder (not shared), then remove it after the question.
    extra = t.scratch / "extra folder ✓ 音楽 🎵"
    extra.mkdir(parents=True, exist_ok=True)
    app.fill("folder-path", str(extra))
    app.click("folder-shared")
    app.click("folder-add")
    app.wait("the new folder", f"return d.findAll('folder').some((x) => x.f.path === {js_str(str(extra))});", 30)
    new = next(f for f in t.api("/api/library")["folders"] if f["path"] == str(extra))
    need(not new["shared"], "the folder was added shared")
    click_in(app, "folder", f"x.f.path === {js_str(str(extra))}", "folder-remove")
    app.wait("question", "return !!d.find('ask-0');")
    q = app.js("return App.asker.heading;")
    need(q == f"Remove {extra} from the library?", f"question: {q}")
    t.guard()
    t.shoot("remove-question", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.wait("folder", f"return d.findAll('folder').some((x) => x.f.path === {js_str(str(extra))});"),
                               click_in(a, "folder", f"x.f.path === {js_str(str(extra))}", "folder-remove"),
                               a.wait("question", "return !!d.find('ask-0');")))
    app.key("Escape")
    app.wait("closed", "return !d.find('ask-0');")
    need(any(f["path"] == str(extra) for f in t.api("/api/library")["folders"]), "Escape removed the folder")
    click_in(app, "folder", f"x.f.path === {js_str(str(extra))}", "folder-remove")
    app.wait("question", "return !!d.find('ask-0');")
    app.click("ask-0")
    app.wait("removed", f"return !d.findAll('folder').some((x) => x.f.path === {js_str(str(extra))});", 30)
    need(not any(f["path"] == str(extra) for f in t.api("/api/library")["folders"]), "not removed")
    # Share and stop sharing a folder.
    inbox = t.st["paths"]["bob_inbox"]
    before = next(f["shared"] for f in t.api("/api/library")["folders"] if f["path"] == inbox)
    click_in(app, "folder", f"x.f.path === {js_str(inbox)}", "folder-share")
    app.wait("toggled", f"return d.findAll('folder').some((x) => x.f.path === {js_str(inbox)} && x.f.shared === {json.dumps(not before)});")
    click_in(app, "folder", f"x.f.path === {js_str(inbox)}", "folder-share")
    app.wait("back", f"return d.findAll('folder').some((x) => x.f.path === {js_str(inbox)} && x.f.shared === {json.dumps(before)});")
    t.guard()
    return f"files: {len(folders)} folders listed; added one unshared, removed it after the question (Escape kept it); share toggled"


def check_keyboard(t):
    app = t.app
    app.go("/", "return !!d.find('library-grid');")
    app.key("F", QT_CONTROL)
    need(app.js("return d.win.activeFocusItem === d.find('search');"), "Ctrl+F does not focus the search field")
    app.type("Tides")
    app.key("Return")
    app.wait("search", "return App.path === '/search' && App.query.q === 'Tides';")
    app.key("Left", QT_ALT)
    app.wait("back", "return App.path === '/';")
    app.key("Right", QT_ALT)
    app.wait("forward", "return App.path === '/search';")
    app.key("Left", QT_ALT)
    app.wait("back", "return App.path === '/' && !!d.find('library-grid');")
    # Tab reaches the cards; Return opens one.
    for _ in range(40):
        app.key("Tab")
        if app.js("const f = d.win.activeFocusItem; return !!f && typeof f.open === 'function' && !!f.release;"):
            break
    else:
        raise Fail("Tab never reached a release card")
    app.key("Return")
    app.wait("release page", "return App.path.startsWith('/release/');")
    app.key("Left", QT_ALT)
    app.wait("back", "return App.path === '/';")
    app.key("2", QT_CONTROL)
    app.wait("files", "return App.path === '/files';")
    app.key("1", QT_CONTROL)
    app.wait("library", "return App.path === '/';")
    return "Ctrl+F, typing and Return search; Alt+Left/Right; Tab to a card and Return opens it; Ctrl+1/2"


def check_theme(t):
    app = t.app
    app.go("/", "return !!d.find('library-grid');")
    need(not app.js("return Theme.dark;"), "light at first (the offscreen system has no dark preference)")
    bg = app.js("return String(d.win.color);")
    app.click("dark")
    app.wait("dark", "return Theme.dark;")
    need(app.js("return String(d.win.color);") != bg, "the window colour did not change")
    t.close(app)
    t.app = app = t.open(t.bob["data_dir"], "app")
    t.connected(app)
    need(app.js("return Theme.dark;"), "dark not remembered after a restart")
    app.click("dark")
    app.wait("light", "return !Theme.dark && Theme.choice === '';")
    return "the Dark switch changes the colours, is remembered across a restart, and switches back"


def check_pages(t):
    app = t.app
    app.go("/nowhere")
    need("No such page." in app.texts(), "unknown route")
    app.go("/")
    return "unknown route"
