"""Checks of the shell: connecting (no node, a node that is not running), the tabs, menus (File → Sync Now included),
status line, keys and colours, File → Import… and a dropped folder, and closing the window with and without "Keep
sharing when the window is closed"."""

import json
import shutil
import time
import zipfile
from pathlib import Path

from apptest import Api
from driver import Fail, need
from helpers import QT_ALT, QT_CONTROL, alive, daemon_pid, gone, js_str, menu, own_node

ORDER = 10
STEPS = ["connect", "shell", "theme", "keys", "import_window", "drop", "keep_sharing", "keep_off"]


def node_api(d):
    a = json.loads((Path(d) / "api.json").read_text())
    return Api({"api": f"http://{a['addr']}", "token_file": str(Path(d) / "api.token")})


def exited(t, app, timeout=30):
    """Waits for an app to end on its own (its window closed); its log is checked."""
    try:
        app.p.wait(timeout)
    except Exception as e:
        raise Fail(f"the app did not end: {e}") from e
    t.log_check(app)
    app.log.close()
    if app in t.apps:
        t.apps.remove(app)
    return app.p.returncode


def check_connect(t):
    """No node: the setup (and nothing to connect elsewhere); then a node whose daemon is not running: the app offers
    to start it, and stops it on quit."""
    d = t.data / "tess"
    shutil.rmtree(d, ignore_errors=True)
    d.mkdir(parents=True)
    app = t.open(d, "tess")
    app.wait("the setup", "return Backend.state === 'no-node' && !!d.find('setup') && !!d.find('setup-new');", 20)
    need(not app.has(name="login-link") and "login" not in " ".join(app.texts()).lower(), "a login link is offered")
    t.guard(app)
    t.close(app)
    need(not (d / "identities").exists(), "a node was made")
    own_node(t, "tess")
    app = t.open(d, "tess")
    # No daemon runs: the app starts it at once.
    app.wait("the node started", "return Backend.state === 'starting' || App.ready;", 20)
    need(not app.has(name="login-link"), "a login link is offered")
    need(not app.has(name="start"), "a Start button")
    t.connected(app, 120)
    need(app.js("return Backend.startedHere;"), "startedHere")
    pid = daemon_pid(d)
    need(pid and alive(pid), "the daemon the app started is not running")
    need((d / "daemon.log").exists(), "daemon.log")
    t.guard(app)
    t.close(app)
    need(gone(pid), f"the daemon the app started ({pid}) still runs after the app quit")
    return f"no node (the setup, no login link), no daemon: started at once (daemon {pid} up, then stopped when the app quit)"


def check_shell(t):
    """The tabs (by click and from the View menu), the player and status line on each, the status line's peers."""
    app = t.app
    app.js("Nav.reset(); return true;")
    app.idle()
    seen = []
    for i, (tab, item) in enumerate([("tab-downloads", "downloads-tab"), ("tab-settings", "settings-tab"),
                                     ("tab-library", "library-tab")]):
        app.click(tab)
        app.wait(tab, f"return Nav.tab === {(i + 1) % 3} && !!d.find({js_str(item)});")
        need(app.has(name="mini-player") and app.has(name="status-peers"), f"no player or status line on {tab}")
        seen.append(item)
    for item, n in [("menu-settings", 2), ("menu-downloads", 1), ("menu-library", 0)]:
        menu(app, "view", item)
        app.wait(item, f"return Nav.tab === {n};")
    st = t.api("/api/status")
    want = st["net"]["connected"] if st.get("net") else None
    app.wait("the status line", "return !!App.status;", 10)
    peers = app.js("return d.find('status-peers').text;")
    if want is None:
        need(peers == "Offline", f"peers {peers!r} for a node without a network")
    else:
        # Peers come and go: within one of the node's count.
        n = int(peers.split()[0])
        need(abs(n - want) <= 1, f"peers {peers!r}, the node says {want}")
    need(app.js("return /B\\/s$/.test(d.find('status-down').text) && /B\\/s$/.test(d.find('status-up').text);"), "rates")
    # The View menu's Filters item shows and hides the filter pane.
    was = app.js("return Nav.filtersShown;")
    menu(app, "view", "menu-filters")
    app.wait("filters toggled", f"return Nav.filtersShown === {json.dumps(not was)};")
    menu(app, "view", "menu-filters")
    app.wait("filters back", f"return Nav.filtersShown === {json.dumps(was)};")
    t.shoot("menu-view", prepare=lambda a: (a.click("menu-view"), a.wait("menu", "return !!d.find('menu-dark');")))
    t.shoot("menu-file", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.click("menu-file"), a.wait("menu", "return !!d.find('menu-quit');")))
    # File → Sync Now: a sync round, its result on the status line.
    app.js("App.say(''); return true;")
    menu(app, "file", "menu-sync")
    app.wait("the sync", "return !d.find('shell').syncing && /^(Synced with \\d+ peers?, |No peers to sync with$)/"
             ".test(App.message);", 120)
    synced = app.js("return App.message;")
    app.click("status-message")
    app.wait("cleared", "return App.message === '';", 5)
    # The spinner at the status line's start while feeds sync: a sync asked from the menu, or the node's own rounds
    # (`syncing` in the status).
    need(isinstance(t.api("/api/status")["net"].get("syncing"), bool), "no syncing in the node's status")
    asked = lambda a: a.js("d.find('shell').syncing = true; return true;")
    asked(app)
    app.wait("the sync spinner", "return d.find('status-syncing').visible;", 5)
    t.shoot("status-syncing", views=[("light", (1440, 900)), ("dark", (800, 600))], prepare=asked)
    app.js("d.find('shell').syncing = false; return true;")
    # The status line's message: news in the text colour, an error in the error colour; a click clears it.
    for fn, colour in [("say", "windowText"), ("fail", "bad")]:
        app.js(f"App.{fn}({js_str('<b>' + fn + '</b> from the app test')}); return true;")
        app.wait(fn, f"const m = d.find('status-message'); return !!m && Qt.colorEqual(m.color, Theme.{colour});", 5)
        app.click("status-message")
        app.wait("cleared", "return App.message === '';", 5)
    return (f"tabs {seen} by click and from View, the player and status line on each ({peers}); View → Filters; "
            f"File → Sync Now ({synced!r}), the sync spinner; the status message for news and errors")


def check_theme(t):
    app = t.app
    need(not app.js("return Theme.dark;"), "light at first (the offscreen system has no dark preference)")
    need(app.js("return Theme.choice;") == "system", "System colours at first")
    bg = app.js("return String(d.win.color);")
    menu(app, "view", "menu-dark")
    app.wait("dark", "return Theme.dark && Theme.choice === 'dark';")
    need(app.js("return String(d.win.color);") != bg, "the window colour did not change")
    t.close(app)
    t.app = app = t.open(t.bob["data_dir"], "app")
    t.connected(app)
    need(app.js("return Theme.dark;"), "dark not remembered after a restart")
    menu(app, "view", "menu-light")
    app.wait("light", "return !Theme.dark && Theme.choice === 'light';")
    menu(app, "view", "menu-system")
    app.wait("system", "return !Theme.dark && Theme.choice === 'system';")
    return "View → Dark changes the colours and is remembered across a restart; Light; System colours"


def check_keys(t):
    app = t.app
    app.js("Nav.reset(); return true;")
    app.key("2", QT_CONTROL)
    app.wait("downloads", "return Nav.tab === 1;")
    app.key("3", QT_CONTROL)
    app.wait("settings", "return Nav.tab === 2;")
    app.key("F", QT_CONTROL)
    app.wait("search focused", "return Nav.tab === 0 && d.win.activeFocusItem === d.find('search');")
    app.type("Tides")
    app.key("Return")
    app.wait("search", "return Nav.query === 'Tides';")
    app.js("Nav.open('artist', 'The Lantern Keepers'); return true;")
    app.wait("a page", "return Nav.page !== null && !!d.find('artist-page');")
    app.key("Left", QT_ALT)
    app.wait("back", "return Nav.page === null && Nav.query === 'Tides';")
    app.key("Right", QT_ALT)
    app.wait("forward", "return Nav.page !== null && Nav.page.kind === 'artist';")
    app.key("1", QT_CONTROL)
    app.wait("library", "return Nav.tab === 0;")
    app.key("O", QT_CONTROL)
    app.wait("the import window", "const s = d.shell(); return !!s && s.importer.visible;")
    app.wait("active", "return d.shell().importer.active;", 5)
    app.key("Escape")
    app.wait("closed by Escape", "return !d.shell().importer.visible;", 5)
    app.js("Nav.reset(); return true;")
    return "Ctrl+2, Ctrl+3, Ctrl+F (search focused), typing and Return search, Alt+Left/Right, Ctrl+1, Ctrl+O, Escape"


def check_import_window(t):
    """File → Import…: the folders and ZIPs of a folder, into a folder, the path, Open → the review window."""
    app = t.app
    rip = Path(t.st["paths"]["second_rip"])
    menu(app, "file", "menu-import")
    app.wait("the import window", "return !!d.find('import-window') || (!!d.shell() && d.shell().importer.visible);")
    app.js(f"const w = d.shell().importer; w.enter(Backend.fileUrl({js_str(str(rip.parent))})); return true;")
    app.wait("its folders", f"const v = d.shell().importer.view; return v.count > 0;")
    names = app.js("return d.findAll('import-entry').map((x) => x.fileName);")
    need(any(rip.name in n for n in names), f"{rip.name} not listed: {names}")
    t.shoot("import-window", window="import-window",
            prepare=lambda a: (a.js("const w = d.shell().importer; if (!w.visible) w.open(); "
                                    f"w.enter(Backend.fileUrl({js_str(str(rip.parent))})); return true;"),
                               a.wait("listed", "return d.shell().importer.view.count > 0;")))
    app.js("const w = d.shell().importer; if (!w.visible) w.open(); return true;")
    app.fill("import-path", str(rip))
    app.click("import-open")
    app.wait("the review window", "const s = d.shell(); return !s.importer.visible && s.review.visible && s.review.importId !== '';", 30)
    iid = app.js("return d.shell().review.importId;")
    path = t.api(f"/api/import/{iid}")["path"]
    need(path == str(rip), f"review of {path}")
    app.wait("the review ready", "const r = d.find('review'); return !!r && r.ready;", 60)
    t.guard(app)
    app.js("d.shell().review.close(); return true;")
    t.api(f"/api/import/{iid}/discard", {})
    return f"File → Import…: {len(names)} entries in {rip.parent.name}; Open {rip.name} → its review ({iid})"


def check_drop(t):
    """What a dropped folder or ZIP does (the drop's own handler: its file URL to a path, POST /api/import, the review
    window); a drag itself cannot be made offscreen."""
    app = t.app
    rip = Path(t.st["paths"]["my_rip"])
    z = t.scratch / "drop" / "Dropped Rip.zip"
    z.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(z, "w") as f:
        for p in sorted(rip.rglob("*")):
            if p.is_file():
                f.write(p, Path(rip.name) / p.relative_to(rip))
    out = []
    for what in (rip, z):
        url = app.js(f"return Backend.fileUrl({js_str(str(what))});")
        need(url.startswith("file://"), f"file URL {url}")
        back = app.js(f"return Backend.localPath({js_str(url)});")
        need(back == str(what), f"localPath({url}) = {back}")
        need(app.js("const a = d.find('drop'); return !!a && a.keys.indexOf('text/uri-list') >= 0;"), "the drop area")
        app.js(f"Nav.importPath(Backend.localPath({js_str(url)})); return true;")
        app.wait("the review window", "const s = d.shell(); return s.review.visible && s.review.importId !== '';", 30)
        iid = app.js("return d.shell().review.importId;")
        got = t.api(f"/api/import/{iid}")
        out.append(f"{what.name} → review {iid}")
        app.wait("the review ready", "const r = d.find('review'); return !!r && (r.ready || r.error !== '');", 90)
        need(app.js("return d.find('review').error;") == "", f"review of {what.name}: " + app.js("return d.find('review').error;"))
        app.js("d.shell().review.close(); return true;")
        t.api(f"/api/import/{iid}/discard", {})
        need(got.get("path") in (str(what), None) or Path(got["path"]).name.startswith(what.stem), f"imported {got.get('path')}")
    # Something that is neither a folder nor a ZIP: a question says why.
    app.js(f"Nav.importPath({js_str(str(t.scratch / 'no such folder'))}); return true;")
    app.wait("the message", "const s = d.shell(); return s.msgBox.visible;", 20)
    heading = app.js("return d.find('msgbox-heading').text;")
    need(heading.startswith("Could not import"), f"heading {heading!r}")
    t.shoot("import-error", window="msgbox", views=[("light", (1440, 900)), ("dark", (1440, 900))],
            prepare=lambda a: (a.js(f"if (!d.shell().msgBox.visible) Nav.importPath({js_str(str(t.scratch / 'no such folder'))}); return true;"),
                               a.wait("shown", "return d.shell().msgBox.visible;")))
    app.js("d.shell().msgBox.close(); return true;")
    return "; ".join(out) + f"; a missing folder: {heading!r}"


def check_keep_sharing(t):
    """With "Keep sharing when the window is closed": the first close asks, and "Keep sharing" turns the setting on;
    closing the window leaves the node running (offscreen has no tray, so the app ends); the next start connects to
    the same daemon; File → Quit stops both."""
    d = own_node(t, "kim")
    app = t.open(d, "kim")
    t.connected(app, 120)
    pid = daemon_pid(d)
    need(pid and alive(pid), "the daemon")
    need(not app.js("return App.keepSharing;"), "Keep sharing is on by default")
    tray = app.js("return Qt.platform.pluginName;")
    app.close_window()
    app.wait("the question", "const b = d.find('ask-0'); return !!b && b.text === 'Keep sharing';", 10)
    need(alive(pid), "the node stopped before the answer")
    t.shoot("close-keep-ask", app=app, views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("ask-0")
    code = exited(t, app)
    need(code == 0, f"the app ended with {code}")
    need(alive(pid), "the node stopped with the window")
    st = node_api(d)("/api/status")
    need(st.get("identity"), f"the node does not answer: {st}")
    # The next start: the same daemon.
    app = t.open(d, "kim")
    t.connected(app, 60)
    need(app.js("return App.keepSharing;"), "Keep sharing not remembered for the data folder")
    need(app.js("return App.keepAsked();"), "the answer not stored")
    need(not app.js("return Backend.startedHere;"), "a second daemon was started")
    need(daemon_pid(d) == pid and alive(pid), f"another daemon: {daemon_pid(d)} (was {pid})")
    t.guard(app)
    # File → Quit: the app and the node it left running end.
    menu(app, "file", "menu-quit")
    exited(t, app)
    need(gone(pid), f"File → Quit left the node ({pid}) running")
    return f"on ({tray}, no tray): window closed, node {pid} still answers; restart reconnected to {pid}; File → Quit stopped it"


def check_keep_off(t):
    """Without the setting (turned off, or "Quit" at the first close of another data folder): closing the window
    stops the node the app started, and once answered the question is not asked again."""
    d = own_node(t, "kim")
    app = t.open(d, "kim")
    t.connected(app, 120)
    pid = daemon_pid(d)
    need(app.js("return App.keepSharing;"), "the setting is kept per data folder")
    app.js("App.setKeepSharing(false); return true;")
    app.close_window()
    exited(t, app)
    need(gone(pid), f"the window closed but the node ({pid}) runs on")
    # Another data folder: off, and its first close asks; "Quit" stops the node.
    e = own_node(t, "kim2")
    app = t.open(e, "kim")
    t.connected(app, 120)
    need(not app.js("return App.keepSharing;"), "Keep sharing on for another data folder")
    pid = daemon_pid(e)
    app.close_window()
    app.wait("the question", "const b = d.find('ask-0'); return !!b && b.text === 'Keep sharing';", 10)
    app.click("ask-1")
    exited(t, app)
    need(gone(pid), f"Quit at the question left the node ({pid}) running")
    # The next close does not ask.
    app = t.open(e, "kim")
    t.connected(app, 120)
    need(app.js("return App.keepAsked() && !App.keepSharing;"), "the Quit answer not stored")
    pid = daemon_pid(e)
    app.close_window()
    exited(t, app)
    need(gone(pid), f"the second close left the node ({pid}) running")
    return (f"off: closing the window stopped node {pid}; another data folder: asked once, Quit stopped its node, "
            f"the next close did not ask")
