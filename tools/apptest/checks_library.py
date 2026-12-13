"""Checks of the Library: the start screen, search, chips, filters, sorts, marks and their hover text, the release,
artist and user pages, Home/Back/Forward, context menus, notes, follow/trust/block, and peer-controlled text shown as
plain text. What the app shows is compared with what bob's node answers (`/api/browse` and the pages' routes)."""

import time
import urllib.parse

from driver import Fail, need
from helpers import js_str

ORDER = 30
STEPS = ["library_start", "search", "chips", "filters", "hide_trusted", "marks", "sorts", "release_page", "table_edges", "history",
         "artist_page", "user_page", "context_menus", "tracks_chip", "notes", "people", "hostile"]


def browse(t, **params):
    p = {k: ("true" if v is True else v) for k, v in params.items() if v not in (None, "", False)}
    return t.api("/api/browse?" + urllib.parse.urlencode(p))


def home(app):
    """The start screen, every filter and the sort back to how they start."""
    app.js("d.closePopups(); Nav.resetFilters(); Nav.sort = 'relevance'; Nav.desc = false; Nav.reset(); "
           "Nav.filtersShown = true; return true;")
    app.wait("the start screen", "return Nav.atHome && !!d.find('results-all') && !d.find('results').loading;", 30)
    app.idle()


def hover_tip(app, name, index=0, timeout=30):
    """Hovers an item and waits for its hover text. On a loaded machine the text can take seconds to show, so the
    pointer is moved there again every 2 s until it does."""
    end = time.time() + timeout
    while True:
        app.cmd({"cmd": "hover", "name": name, "index": index})
        try:
            return app.wait("the hover text", "return d.findAll('tip').length > 0;", 2)
        except Fail:
            if time.time() >= end:
                raise


def in_section(app, section, kind, field):
    """The `field` of each shown `kind` item inside the shown item named `section`."""
    return app.js(f"""const s = d.find({js_str(section)});
        if (!s) return null;
        return d.all(s).filter((x) => x.objectName === {js_str(kind)} && d.shown(x)).map((x) => x.{field});""")


def grid(app, kind, field):
    return in_section(app, "results-grid", kind, field)


def chip(app, name):
    app.click(f"chip-{name}")
    app.wait(f"the {name} chip", f"return Nav.category === {js_str(name)} && !d.find('results-all');", 20)
    if name == "tracks":
        app.wait("the tracks", "const t = d.find('tracks-table'); return (!!t && t.count > 0) || !!d.find('nothing-found');", 30)
    else:
        app.wait("the grid", "const g = d.find('results-grid'); return (!!g && g.count > 0) || !!d.find('nothing-found');", 30)
    app.idle()


def first_tile(app, match_js="true"):
    """Clicks the first shown release tile for which `match_js` (with `x` the tile, `x.r` its release) holds."""
    app.frame()
    ok = app.js(f"""const x = d.findAll('release-tile').find((x) => !!x.r && ({match_js}));
        if (!x) return false;
        d.click(x);
        return true;""")
    need(ok, f"no release tile where {match_js}")


def release_loaded(app, rid=None):
    cond = f"pg.r.id === {js_str(rid)}" if rid else "true"
    app.wait("the release page", f"const pg = d.find('release-page'); return !!pg && !!pg.r && {cond};", 30)
    app.idle()


def check_library_start(t):
    app = t.app
    home(app)
    want = browse(t, kind="all", limit=24)
    parts = {}
    for part, kind, field, key in [("releases", "release-tile", "r.id", "id"), ("users", "user-tile", "u.key", "key"),
                                   ("artists", "artist-tile", "artist.name", "name")]:
        shown = in_section(app, part, kind, field) or []
        api = [x[key] for x in want[part]["items"]]
        need(shown == api[:len(shown)], f"{part}: shown {shown[:5]}, the node {api[:5]}")
        need(bool(shown) == bool(api), f"{part}: {len(shown)} shown, {len(api)} from the node")
        parts[part] = f"{len(shown)}/{want[part]['total']}"
    rows = app.js("const s = d.find('tracks'); if (!s) return []; const t = d.all(s).find((x) => x.objectName === 'tracks-table' "
                  "|| (typeof x.playList === 'function')); return t ? t.playList().map((r) => r.pcm_id) : [];")
    api = [x["pcm_id"] for x in want["tracks"]["items"]]
    need(rows == api[:len(rows)] and bool(rows) == bool(api), f"tracks: shown {rows[:3]}, the node {api[:3]}")
    parts["tracks"] = f"{len(rows)}/{want['tracks']['total']}"
    need(not app.has(name="best"), "a Best section without a search")
    t.guard()
    t.shoot("library-start")
    return "start screen: " + ", ".join(f"{k} {v}" for k, v in parts.items()) + " (shown/total), the node's order"


def check_search(t):
    app = t.app
    home(app)
    app.fill("search", "Harbo")
    app.wait("the search", "return Nav.query === 'Harbo' && !!d.find('results-all') && !d.find('results').loading;", 20)
    app.idle()
    want = browse(t, kind="all", limit=24, q="Harbo")
    shown = in_section(app, "releases", "release-tile", "r.title") or []
    api = [x["title"] for x in want["releases"]["items"]]
    need(shown == api[:len(shown)] and shown, f"releases for Harbo: {shown} vs {api}")
    best = app.js("const b = d.find('best'); return !!b;")
    need(best == bool(want.get("best")), f"Best shown {best}, the node has {len(want.get('best') or [])}")
    need(app.js("return d.win.title;").startswith("Sazanami"), "window title")
    t.guard()
    t.shoot("search")
    # Escape clears it.
    app.js("d.find('search').forceActiveFocus(); return true;")
    app.key("Escape")
    app.wait("cleared", "return Nav.query === '' && Nav.atHome;")
    app.fill("search", "zzzz no such thing")
    app.wait("nothing", "return !!d.find('nothing-found');", 20)
    need("Nothing found." in app.texts(), "Nothing found.")
    t.shoot("nothing-found", views=[("light", (800, 600)), ("dark", (1440, 900))])
    home(app)
    return f"'Harbo': {len(shown)} releases ({api[:3]}…), Best {'shown' if best else 'absent'}; Escape cleared it; Nothing found."


def check_chips(t):
    app = t.app
    home(app)
    out = []
    for name, kind, field, key in [("releases", "release-tile", "r.id", "id"), ("users", "user-tile", "u.key", "key"),
                                   ("artists", "artist-tile", "artist.name", "name")]:
        chip(app, name)
        want = browse(t, kind=name, limit=60)
        shown = grid(app, kind, field) or []
        api = [x[key] for x in want["items"]]
        need(shown and shown == api[:len(shown)], f"{name}: shown {shown[:4]} vs {api[:4]}")
        need(app.js(f"return d.find('chip-{name}').checked;"), f"chip {name} not checked")
        out.append(f"{name} {len(shown)}/{want['total']}")
        t.shoot(f"chip-{name}")
    chip(app, "tracks")
    want = browse(t, kind="tracks", limit=200)
    rows = app.js("return d.find('tracks-table').playList().map((r) => r.pcm_id + '/' + r.release.id);")
    api = [x["pcm_id"] + "/" + x["release"]["id"] for x in want["items"]]
    need(rows == api[:len(rows)] and rows, f"tracks {rows[:3]} vs {api[:3]}")
    out.append(f"tracks {len(rows)}/{want['total']}")
    t.shoot("chip-tracks")
    # The chip shown, clicked again: everything.
    app.click("chip-tracks")
    app.wait("all again", "return Nav.category === 'all' && !!d.find('results-all');")
    need(not app.js("return d.find('chip-tracks').checked;"), "the tracks chip still checked")
    return "; ".join(out) + "; the tracks chip again: all"


def check_filters(t):
    app = t.app
    home(app)
    chip(app, "releases")
    need(app.has(name="filter-pane"), "the filter pane")
    t.shoot("filters", filters=True)
    before = grid(app, "release-tile", "r.class") or []
    app.click("filter-net")
    app.wait("net left out", "return Nav.params().show === 'local,shared,unshared,own,trusted';")
    app.wait("the grid", "const g = d.find('results-grid'); return !!g && !d.find('results').loading;")
    app.idle()
    want = browse(t, kind="releases", limit=60, show="local,shared,unshared,own,trusted")
    shown = grid(app, "release-tile", "r.id") or []
    need(shown == [x["id"] for x in want["items"]][:len(shown)], "the grid without net")
    classes = set(grid(app, "release-tile", "r.class") or [])
    need("net" not in classes, f"a net release with net unticked: {classes}")
    need(app.js("return Nav.filtered;"), "Nav.filtered")
    # A type and a year.
    app.click("filter-cd")
    app.wait("cd left out", "return Nav.params().type === 'digital,vinyl,cassette';")
    app.idle()
    types = set(x["kind"] for x in browse(t, kind="releases", limit=60, show="local,shared,unshared,own,trusted",
                                          type="digital,vinyl,cassette")["items"])
    need("cd" not in types, f"types {types}")
    years = sorted({x.get("year") for x in browse(t, kind="releases", limit=500)["items"] if x.get("year")})
    year = years[len(years) // 2] if years else 2000
    app.fill("filter-yearFrom", str(year))
    app.wait("from", f"return Nav.yearFrom === {year};")
    app.idle()
    got = grid(app, "release-tile", "r.year") or []
    need(all((y or 0) >= year for y in got), f"years from {year}: {got}")
    t.shoot("filters-set", views=[("light", (1440, 900)), ("dark", (800, 600))], filters=True)
    # After a restart the classes shown stay; the types and years do not.
    t.close(app)
    app = t.app = t.open(t.bob["data_dir"], "app")
    t.connected(app, 60)
    kept = app.js("return [Nav.classes.net, Nav.classes.own, Nav.kinds.cd, Nav.yearFrom];")
    need(kept == [False, True, True, 0], f"after a restart (net, own, cd, from): {kept}")
    home(app)
    chip(app, "releases")
    app.click("filter-reset")
    app.wait("reset", "return !Nav.filtered;")
    app.idle()
    after = grid(app, "release-tile", "r.class") or []
    need(len(after) == len(before), f"after Reset {len(after)} releases, before {len(before)}")
    # Every class unticked, and the unsigned releases (From): nothing.
    for c in ("net", "unsigned", "shared", "unshared", "own"):
        app.click(f"filter-{c}")
    app.wait("nothing", "return Nav.params().show === 'none' && !!d.find('nothing-found');")
    app.click("filter-reset")
    app.wait("reset", "return !Nav.filtered;")
    home(app)
    return (f"net unticked: {len(shown)} releases, none from the network; CD unticked; from {year}: {len(got)}; "
            f"after a restart net still unticked, CD and years cleared; Reset: {len(after)} again; every class "
            f"unticked: Nothing found.")


def check_hide_trusted(t):
    """From trusted users unticked: dave (trusted through carol, followed by no one) leaves the users and his own
    version of Harbor Lights the releases; alice's version, which dave signed too, stays. Kept across a restart."""
    app = t.app
    home(app)
    off = "net,local,shared,unshared,own"
    dave = t.st["nodes"]["dave"]["key"]
    his, hers = t.st["records"]["harbor_dave"]["version"], t.st["records"]["harbor_alice"]["version"]

    def keys(kind, field, **params):
        return [x[field] for x in browse(t, kind=kind, limit=500, **params)["items"]]

    need({his, hers} <= set(keys("releases", "id")), "dave's or alice's Harbor Lights missing with every box ticked")
    need(dave in keys("users", "key"), "dave not among the users with every box ticked")
    need(app.js("return d.find('filter-trusted').checked && d.find('filter-trusted').text === 'From trusted users';"),
         "From trusted users not ticked at the start")
    app.click("filter-trusted")
    app.wait("trusted left out", f"return Nav.params().show === {js_str(off)};")
    app.wait("the results", "return !!d.find('results-all') && !d.find('results').loading;", 30)
    app.idle()
    want = browse(t, kind="all", limit=24, show=off)
    parts = []
    for part, kind, field, key in [("releases", "release-tile", "r.id", "id"), ("users", "user-tile", "u.key", "key"),
                                   ("artists", "artist-tile", "artist.name", "name")]:
        shown = in_section(app, part, kind, field) or []
        api = [x[key] for x in want[part]["items"]]
        need(shown == api[:len(shown)] and bool(shown) == bool(api), f"{part}: shown {shown[:5]}, the node {api[:5]}")
        parts.append(f"{part} {len(shown)}/{want[part]['total']}")
    rels, users = keys("releases", "id", show=off), keys("users", "key", show=off)
    need(his not in rels, "dave's own Harbor Lights still listed with From trusted users unticked")
    need(hers in rels, "alice's Harbor Lights (dave signed it too) left out")
    need(dave not in users, "dave still among the users")
    need(app.js("return Nav.filtered;"), "Nav.filtered")
    t.shoot("trusted-off", filters=True)
    chip(app, "users")
    chipped = grid(app, "user-tile", "u.key") or []
    need(chipped and chipped == users[:len(chipped)], f"users: shown {chipped}, the node {users}")
    t.shoot("trusted-off-users", views=[("light", (1440, 900)), ("dark", (800, 600))], filters=True)
    # After a restart it stays unticked, and the results follow it.
    t.close(app)
    app = t.app = t.open(t.bob["data_dir"], "app")
    t.connected(app, 60)
    kept = app.js("return [Nav.classes.trusted, Nav.classes.net, Nav.params().show || ''];")
    need(kept == [False, True, off], f"after a restart (trusted, net, show): {kept}")
    need(not app.js("return d.find('filter-trusted').checked;"), "From trusted users ticked after a restart")
    app.wait("the results", "return !!d.find('results-all') && !d.find('results').loading;", 30)
    app.idle()
    shown = in_section(app, "users", "user-tile", "u.key") or []
    need(shown and dave not in shown, f"users after a restart: {shown}")
    app.click("filter-reset")
    app.wait("reset", "return !Nav.filtered && Nav.classes.trusted && Nav.params().show === undefined;")
    home(app)
    return (f"unticked: {', '.join(parts)} (shown/total) = the node's; dave and his own Harbor Lights gone, alice's "
            f"(also signed by dave) kept; users chip {len(chipped)} without dave; after a restart still unticked; Reset "
            f"ticks it again")


def check_marks(t):
    """A mark's hover text is the filter pane's words for its class."""
    app = t.app
    home(app)
    chip(app, "releases")
    words = app.js("return Nav.classNames;")
    # The filter pane's marks have their words beside them and no hover text; the grid's have it.
    marks = app.js("return d.findAll('mark').map((m) => [m.cls, m.tip]);")
    need(any(tip for _, tip in marks), "no mark with a hover text shown")
    seen = {}
    for i, (cls, has_tip) in enumerate(marks):
        if not has_tip or cls in seen:
            continue
        try:
            hover_tip(app, "mark", i)
        except Fail as e:
            raise Fail(f"{e}; {mark_state(app, i)}") from e
        tip = app.js("return d.findAll('tip').map((x) => x.text);")
        need(tip == [words[cls]], f"{cls}: hover text {tip}, the filter pane says {words[cls]!r}")
        seen[cls] = tip[0]
        if len(seen) == 1:
            t.shoot("mark-tip", views=[("light", (1440, 900)), ("dark", (1440, 900))],
                    prepare=lambda a, i=i: hover_tip(a, "mark", i))
        app.cmd({"cmd": "hover", "name": "chip-releases"})
        app.wait("gone", "return d.findAll('tip').length === 0;", 30)
    # A tool button shown as an icon only says its name the same way.
    hover_tip(app, "nav-home")
    tip = app.js("return d.findAll('tip').map((x) => x.text);")
    need(tip == ["Home"], f"Home button: hover text {tip}")
    app.cmd({"cmd": "hover", "name": "chip-releases"})
    app.wait("gone", "return d.findAll('tip').length === 0;", 30)
    # The filter pane shows the same words beside the same marks.
    pane = app.js("return ['net', 'unsigned', 'shared', 'unshared', 'own'].map((c) => d.find('filter-' + c).text);")
    need(pane == [words[c] for c in ("net", "local", "shared", "unshared", "own")], f"filter pane {pane}")
    home(app)
    return ("hover texts " + ", ".join(f"{k}: {v!r}" for k, v in seen.items()) + " = the filter pane's; "
            "the Home button's: 'Home'")


def mark_state(app, i):
    """What a mark's hover handler and hover text loader hold, for a failure message."""
    return app.js(f"""const m = d.findAll('mark')[{i}]; if (!m) return 'mark gone';
        const out = [];
        for (let k = 0; k < m.data.length; k++) {{
            const x = m.data[k];
            if (x.hovered !== undefined) out.push('hover handler hovered=' + x.hovered + ' enabled=' + x.enabled);
            if (x.sourceComponent !== undefined) out.push('loader active=' + x.active + ' status=' + x.status
                + (x.item ? ' tip visible=' + x.item.visible + ' opened=' + x.item.opened : ''));
        }}
        const p = m.mapToItem(null, m.width / 2, m.height / 2);
        out.push('at ' + Math.round(p.x) + ',' + Math.round(p.y) + ' meaning ' + m.meaning);
        return out.join('; ');""")


def check_sorts(t):
    app = t.app
    home(app)
    chip(app, "releases")
    out = []
    for key, label in [("title", "Title"), ("artist", "Artist"), ("date", "Release date")]:
        app.click("sort")
        app.wait("the choices", f"return !!d.byText({js_str(label)});")
        app.click(text=label)
        app.wait(label, f"return Nav.sort === {js_str(key)};")
        app.idle()
        for desc in (False, True):
            if desc:
                app.click("sort-direction")
                app.wait("descending", "return Nav.desc;")
                app.idle()
            shown = grid(app, "release-tile", "r.id") or []
            api = [x["id"] for x in browse(t, kind="releases", limit=60, sort=key, desc=desc)["items"]]
            need(shown == api[:len(shown)] and shown, f"sort {key} desc={desc}: {shown[:4]} vs {api[:4]}")
        app.click("sort-direction")
        app.wait("ascending", "return !Nav.desc;")
        out.append(label)
    t.shoot("sort-menu", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.click("sort"), a.wait("open", "return !!d.byText('Release date');")))
    app.js("d.closePopups(); return true;")
    # The tracks chip offers its own sorts; its header sorts too.
    chip(app, "tracks")
    app.click("sort")
    app.wait("Length", "return !!d.byText('Length');")
    app.click(text="Length")
    app.wait("length", "return Nav.sort === 'length';")
    app.idle()
    rows = app.js("return d.find('tracks-table').playList().map((r) => r.pcm_id + '/' + r.release.id);")
    api = [x["pcm_id"] + "/" + x["release"]["id"] for x in browse(t, kind="tracks", limit=200, sort="length")["items"]]
    need(rows == api[:len(rows)], "tracks by length")
    app.click("header-title")
    app.wait("by title", "return Nav.sort === 'title';")
    home(app)
    return "releases by " + ", ".join(out) + " both ways = the node's order; tracks by Length; a header sorts"


def net_release(t):
    """A release on the network (not here) with versions, files and a record: Harbor Lights."""
    items = browse(t, kind="releases", limit=500, q="Harbor Lights")["items"]
    for x in items:
        if x["class"] == "net" and x.get("record"):
            return x
    raise Fail(f"no Harbor Lights on the network: {[(x['title'], x['class']) for x in items]}")


def check_release_page(t):
    app = t.app
    home(app)
    rel = net_release(t)
    app.fill("search", "Harbor Lights")
    app.wait("results", "return Nav.query === 'Harbor Lights' && !d.find('results').loading;")
    app.idle()
    first_tile(app, f"x.r.id === {js_str(rel['id'])}")
    release_loaded(app, rel["id"])
    page = t.api(f"/api/release/{urllib.parse.quote(rel['id'], safe='')}")
    need(app.js("return d.find('release-title').text;") == page["title"], "title")
    facts = app.js("return d.find('release-facts').text;")
    need(page.get("kind", "").lower() in facts.lower() or not page.get("kind"), f"facts {facts!r}")
    tracks = app.js("return d.find('release-tracks').count;")
    want = sum(len(dd["tracks"]) for dd in page["discs"])
    need(tracks == want, f"{tracks} track rows, {want} on the page")
    need(app.has(name="release-download") and not app.has(name="release-sign"), "Download for a network release")
    t.guard()
    t.shoot("release")
    out = [f"{page['title']}: {tracks} tracks"]
    for tab, table, n in [("versions", "release-versions", len(page.get("versions") or [])),
                          ("files", "release-files", len(page.get("files") or []))]:
        app.click(f"release-tab-{tab}")
        app.wait(tab, f"return !!d.find({js_str(table)});")
        got = app.js(f"return d.find({js_str(table)}).count;")
        need(got == n, f"{tab}: {got} rows, {n} on the page")
        if tab == "versions":
            # The shown version's row: signed when the page says, with the page's log score.
            shown = app.js("""const v = d.find('release-versions'); const x = v.model.find((r) => r.current);
                return x ? {signed: v.cell(x, 'signed'), log: v.cell(x, 'log'), want: Fmt.day(%d)} : null;"""
                           % (page.get("signed_ms") or 0))
            need(shown and shown["signed"] == shown["want"], f"versions: the shown row's Signed {shown}")
            log_score = (page.get("log") or {}).get("score")
            need(shown["log"] == (f"{log_score} %" if log_score is not None else ""), f"versions: Log {shown}")
        t.shoot(f"release-{tab}", views=[("light", (1440, 900)), ("dark", (800, 600))])
        out.append(f"{n} {tab}")
    app.click("release-tab-notes")
    app.wait("notes", "return !!d.find('notes');")
    n = len(page.get("notes") or [])
    got = app.js("const t = d.find('notes-table'); return t ? t.count : 0;")
    need(got == n, f"notes: {got} rows, {n} on the page")
    t.shoot("release-notes", views=[("light", (1440, 900)), ("dark", (800, 600))])
    out.append(f"{n} notes")
    # Also on and More by: what the node gives.
    for sec, key in [("also-on", "also_on"), ("more-by", "more_by")]:
        ids = in_section(app, sec, "release-tile", "r.id") or []
        need(ids == [x["id"] for x in page.get(key) or []][:len(ids)], f"{sec}: {ids}")
    app.click("release-tab-tracks")
    return "; ".join(out)


def check_table_edges(t):
    """A table that fits its rows takes clicks down to the last row's lower edge: no idle scroll bar over it."""
    app = t.app
    home(app)
    rel = net_release(t)
    app.open("release", rel["id"], "const p = d.find('release-page'); const t = d.find('release-tracks'); "
                                   "return !!p && !!p.r && !!t && t.count > 0;")
    app.idle()
    last = ("const t = d.find('release-tracks'); "
            "const r = d.all(t).find((x) => x.objectName === 'row' && x.index === t.count - 1 && d.shown(x));")
    bars = app.js("const t = d.find('release-tracks'); return d.all(t).filter((x) => x.orientation !== undefined "
                  "&& x.policy !== undefined && d.shown(x)).length;")
    need(bars == 0, f"{bars} scroll bar(s) shown over a table that scrolls nowhere")
    n = app.js("return d.find('release-tracks').count;")
    # Two pixels above the last row's lower edge: on its title, then on its tick box.
    app.js(last + " const c = d.within(r, 'cell-title'); return d.clickAt(c, 0.5, (c.height - 2) / c.height);")
    app.wait("the last row picked", "const t = d.find('release-tracks'); return t.current === t.count - 1;", 5)
    # The tick box is taller than its row: the point is the row's, in the box's coordinates.
    tick = (last + " const c = d.within(r, 'row-check'); "
            "return d.clickAt(c, 0.5, c.mapFromItem(r, 0, r.height - 2).y / c.height);")
    app.js(tick)
    app.wait("the last row ticked", "return d.find('release-tracks').checkedCount === 1;", 5)
    app.js(tick)
    app.wait("the last row unticked", "return d.find('release-tracks').checkedCount === 0;", 5)
    home(app)
    return f"{rel['title']}: no scroll bar shown; row {n} of {n} picked and ticked 2 px above its lower edge"


def check_history(t):
    """Home, Back and Forward across pages."""
    app = t.app
    home(app)
    rel = net_release(t)
    app.open("release", rel["id"], "const p = d.find('release-page'); return !!p && !!p.r;")
    app.click("credit")
    app.wait("the artist page", "return Nav.page.kind === 'artist' && !!d.find('artist-page');")
    artist = app.js("return Nav.page.id;")
    app.click("nav-back")
    app.wait("back on the release", f"return Nav.page.kind === 'release' && Nav.page.id === {js_str(rel['id'])};")
    need(app.js("return Nav.forward.length;") == 1, "Forward")
    app.click("release-signer")
    app.wait("the user page", "return Nav.page.kind === 'user' && !!d.find('user-page');")
    need(app.js("return Nav.forward.length;") == 0, "Forward kept after a new page")
    app.click("nav-home")
    app.wait("home", "return Nav.atHome && !!d.find('results-all');")
    app.click("nav-back")
    app.wait("the user page again", "return !!Nav.page && Nav.page.kind === 'user';")
    app.click("nav-back")
    app.wait("the release again", "return !!Nav.page && Nav.page.kind === 'release';")
    app.click("nav-forward")
    app.wait("the user page again", "return !!Nav.page && Nav.page.kind === 'user';")
    need(app.js("return d.find('nav-forward').enabled;"), "Forward off with a page ahead")
    home(app)
    return f"release → artist {artist!r} → Back → signer → Home → Back, Back → Forward"


def check_artist_page(t):
    app = t.app
    home(app)
    name = browse(t, kind="artists", limit=5)["items"][0]["name"]
    app.open("artist", name, "const p = d.find('artist-page'); return !!p && !!p.a;")
    a = t.api("/api/artist?" + urllib.parse.urlencode({"name": name}))
    need(app.js("return d.find('artist-name').text;") == a["name"], "name")
    rel = in_section(app, "artist-releases", "release-tile", "r.id") or []
    need(rel == [x["id"] for x in a["releases"]], f"releases {rel}")
    t.guard()
    t.shoot("artist")
    total = a["tracks"]["total"]
    if total > 5:
        app.click("show-all")
        app.wait("every track", "return d.find('artist-page').allTracks;")
        app.idle()
        need(app.js("return d.findAll('row').length;") >= min(total, 20), "the tracks expanded")
        app.click("show-fewer")
        app.wait("fewer", "return !d.find('artist-page').allTracks;")
    home(app)
    return f"{name}: {len(rel)} releases, {total} tracks"


def check_user_page(t):
    app = t.app
    home(app)
    alice = t.st["nodes"]["alice"]
    app.open("user", alice["key"], "const p = d.find('user-page'); return !!p && !!p.u;")
    k = t.api(f"/api/key/{alice['key']}")
    need(app.js("return d.find('user-name').text;") == (k.get("name") or k["fp"]), "name")
    rel = in_section(app, "user-releases", "release-tile", "r.id") or []
    api = [x["id"] for x in browse(t, kind="releases", by=alice["key"], sort="date", desc=True, limit=60)["items"]]
    need(rel and rel == api[:len(rel)], f"releases shown {rel[:3]}, the node {api[:3]}")
    total = len(api)
    rel = len(rel)
    t.guard()
    t.shoot("user")
    me = t.bob["key"]
    app.open("user", me, "const p = d.find('user-page'); return !!p && !!p.u;")
    need(app.has(name="user-edit") and not app.has(name="user-follow"), "own page: Edit profile, no Follow")
    t.shoot("user-own", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("user-edit")
    app.wait("Settings", "return Nav.tab === 2;")
    home(app)
    return f"alice: {rel} of {total} releases; own page: Edit profile → Settings"


def check_context_menus(t):
    app = t.app
    home(app)
    chip(app, "releases")
    app.click("release-tile", right=True)
    app.wait("the release menu", "return !!d.find('menu-open') && !!d.find('menu-act');")
    r = app.js("return d.shell().releaseMenu.r;")
    act = app.js("return d.find('menu-act').text;")
    want = {"local": "Sign…", "own": "Edit…"}.get(r["class"], "Download…")
    need(act == want, f"{r['class']}: {act!r}")
    t.shoot("release-menu", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.click("release-tile", right=True), a.wait("menu", "return !!d.find('menu-open');")))
    app.click("release-tile", right=True)
    app.wait("the release menu", "return !!d.find('menu-open');")
    app.click("menu-open")
    release_loaded(app, r["id"])
    home(app)
    chip(app, "tracks")
    app.click("row", right=True)
    app.wait("the track menu", "return !!d.find('menu-open-release');")
    tr = app.js("return d.shell().trackMenu.t;")
    t.shoot("track-menu", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.click("row", right=True), a.wait("menu", "return !!d.find('menu-open-release');")))
    app.click("row", right=True)
    app.wait("the track menu", "return !!d.find('menu-open-release');")
    app.click("menu-open-release")
    release_loaded(app, tr["release"]["id"])
    home(app)
    return f"release menu on {r['title']!r} ({act}) → Open; track menu on {tr['title']!r} → Open release"


def check_tracks_chip(t):
    """Network tracks are ticked and downloaded together; held ones cannot be ticked."""
    app = t.app
    home(app)
    chip(app, "tracks")
    rows = app.js("return d.find('tracks-table').playList().map((r) => ({held: r.held, id: r.pcm_id}));")
    net = [i for i, r in enumerate(rows) if not r["held"]]
    held = [i for i, r in enumerate(rows) if r["held"]]
    need(net, "no network track")
    need(not app.js("return d.find('tracks-download').enabled;"), "Download on with nothing ticked")
    app.js(f"const t = d.find('tracks-table'); t.setChecked(t.keyOf(t.rowAt({net[0]}), {net[0]}), true); return true;")
    app.wait("one ticked", "return d.find('tracks-table').checkedCount === 1;")
    need(app.js("return d.find('tracks-download').text;") == "Download 1 track…", "Download 1 track…")
    if held:
        need(not app.js(f"const t = d.find('tracks-table'); return t.checkableRow(t.rowAt({held[0]}));"), "a held track can be ticked")
    t.shoot("tracks-ticked", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("tracks-download")
    app.wait("the download window", "return d.shell().download.visible;")
    app.js("d.shell().download.close(); return true;")
    home(app)
    return f"{len(rows)} tracks ({len(net)} on the network); one ticked → Download 1 track… → the download window"


def check_notes(t):
    app = t.app
    home(app)
    rel = net_release(t)
    app.open("release", rel["id"], "const p = d.find('release-page'); return !!p && !!p.r;")
    app.click("release-tab-notes")
    app.wait("notes", "return !!d.find('note-add');")
    text = "A note from the app test <b>not bold</b> &amp;"
    app.fill("note-text", text)
    app.click("note-add")
    app.wait("the note", f"return !!d.find('notes-table') && d.texts().some((x) => x.indexOf({js_str(text)}) >= 0);", 30)
    page = t.api(f"/api/release/{urllib.parse.quote(rel['id'], safe='')}")
    mine = [x for x in page["notes"] if x.get("text") == text]
    need(mine and mine[0].get("retractable"), f"the note on the node: {mine}")
    t.guard()
    # Retract it: select its row, Retract, the question.
    i = app.js(f"const t = d.find('notes-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).text === {js_str(text)}) return i; return -1;")
    need(i >= 0, "the note's row")
    app.js(f"d.find('notes-table').current = {i}; return true;")
    app.click("note-retract")
    app.wait("the question", "return d.shell().msgBox.visible;")
    app.click("msgbox-ok")
    app.wait("retracted", f"return !d.texts().some((x) => x.indexOf({js_str(text)}) >= 0);", 30)
    page = t.api(f"/api/release/{urllib.parse.quote(rel['id'], safe='')}")
    need(not [x for x in page["notes"] if x.get("text") == text], "the note is still there")
    # A metadata note needs its field.
    app.click("note-kind")
    app.wait("kinds", "return !!d.find('note-kind-metadata');")
    app.click("note-kind-metadata")
    app.wait("the field", "return !!d.find('note-field');")
    home(app)
    return f"a comment added on {rel['title']} (shown as plain text), retracted after the question; Metadata asks for its field"


def check_people(t):
    app = t.app
    home(app)
    erin = t.st["nodes"]["erin"]
    key = erin["key"]
    app.open("user", key, "const p = d.find('user-page'); return !!p && !!p.u;")

    def follows():
        return [f["key"] for f in t.api("/api/follows")["following"]]

    was = key in follows()
    if was:
        app.click("user-unfollow")
        app.click("msgbox-ok")
        app.wait("unfollowed", "return !!d.find('user-follow');", 30)
    app.click("user-follow")
    app.wait("followed", "return !!d.find('user-unfollow');", 30)
    need(key in follows(), "not followed")
    app.click("user-trust")
    app.wait("trusted", "return d.find('user-trust').text === 'Stop trusting';", 30)
    need(t.api(f"/api/key/{key}").get("you_trust"), "you_trust")
    app.click("user-trust")
    app.wait("untrusted", "return d.find('user-trust').text === 'Trust';", 30)
    app.click("user-unfollow")
    app.wait("the question", "return d.shell().msgBox.visible;")
    t.shoot("unfollow-question", window="msgbox", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    app.click("msgbox-ok")
    app.wait("unfollowed", "return !!d.find('user-follow');", 30)
    need(key not in follows(), "still followed")
    app.click("user-block")
    app.wait("the question", "return d.shell().msgBox.visible;")
    app.click("msgbox-ok")
    app.wait("blocked", "return d.find('user-block').text === 'Unblock';", 30)
    need(t.api(f"/api/key/{key}").get("you_block"), "you_block")
    t.shoot("user-blocked", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("user-block")
    app.wait("unblocked", "return d.find('user-block').text === 'Block';", 30)
    need(not t.api(f"/api/key/{key}").get("you_block"), "still blocked")
    if was:
        app.click("user-follow")
        app.wait("followed", "return !!d.find('user-unfollow');", 30)
    home(app)
    return "erin: Follow, Trust, Stop trusting, Unfollow (asked), Block (asked), Unblock — each seen by the node"


def check_hostile(t):
    """Peer-controlled text (titles, names, notes, file names) with markup shows as plain text."""
    app = t.app
    home(app)
    h = t.st["hostile_by_field"]
    title = h["album"]
    app.js(f"Nav.search({js_str(title)}); return true;")
    app.wait("results", "return !d.find('results').loading && !!d.find('results-all');", 20)
    app.idle()
    need(title in app.texts(), "the hostile title is not shown as text")
    t.guard()
    rid = t.st["records"]["hostile"].get("version")
    rows = browse(t, kind="releases", q=title, limit=5)["items"]
    need(rows, "the node does not find the hostile release")
    app.open("release", rows[0]["id"], "const p = d.find('release-page'); return !!p && !!p.r;")
    t.guard()
    t.shoot("hostile-release")
    for tab in ("files", "notes"):
        app.click(f"release-tab-{tab}")
        app.idle()
        t.guard()
    shown = [s for s in t.st["hostile"] if s in app.texts()]
    app.open("user", t.st["nodes"]["carol"]["key"], "const p = d.find('user-page'); return !!p && !!p.u;")
    t.guard()
    t.shoot("hostile-user", views=[("light", (1440, 900)), ("dark", (800, 600))])
    home(app)
    return f"hostile release ({rid}) and carol's page: {len(shown)} hostile strings shown as typed; every text element plain"

