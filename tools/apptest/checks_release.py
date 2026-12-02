"""Checks of the release page (with the picture and download dialogs), the log page and the downloads page."""

import json
import shutil
import time
import urllib.error
import urllib.request

from driver import Fail, need


def js_str(s):
    return json.dumps(s)


def raw(t, path):
    """A GET on bob's API: (status, content type, body)."""
    req = urllib.request.Request(t.api.base + path)
    req.add_header("Authorization", f"Bearer {t.api.token}")
    req.add_header("User-Agent", "sazanami-apptest")
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.headers.get("content-type", ""), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type", ""), e.read()


def wait_api(what, fn, timeout=60, every=0.5):
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(every)
    raise Fail(f"timed out waiting for {what}")


def texts_in(app, name):
    """The strings shown inside each shown item named `name`."""
    return app.js(f"""return d.findAll({js_str(name)}).map((x) => d.all(x)
        .filter((i) => typeof i.text === 'string' && i.text !== '' && d.shown(i)).map((i) => i.text));""")


def click_in(app, outer, match_js, inner):
    """Clicks the `inner` item inside the shown `outer` item for which `match_js` (with `x` the outer item) holds."""
    app.frame()
    ok = app.js(f"""
        const x = d.findAll({js_str(outer)}).find((x) => {match_js});
        if (!x) return false;
        const b = d.within(x, {js_str(inner)});
        if (!b) return false;
        d.click(b);
        return true;""")
    need(ok, f"no {inner} in a {outer} where {match_js}")


def row_cells(app, name):
    return app.js(f"return d.findAll({js_str(name)}).map((x) => x.cells);")


def scroll_to(app, name):
    ok = app.js(f"""
        const it = d.find({js_str(name)});
        const pg = d.find('page').item;
        if (!it || !pg) return false;
        const y = it.mapToItem(pg.contentItem, 0, 0).y - 12;
        pg.contentY = Math.max(0, Math.min(pg.contentHeight - pg.height, y));
        return true;""")
    need(ok, f"{name} not shown")


def shoot_each(t, name, setup, views=None, scales=(1, 2), prepare=None):
    """Screenshots as t.shoot takes them, but one view at a time, running `setup(app)` once the window has the view's
    size (where the page is scrolled to, or the line shown, depends on the size). `prepare(app2)` brings the second app
    to the same state first."""
    n = t.n
    for theme, (w, h) in views or VIEWS_ALL:
        def prep(a, w=w, h=h):
            if prepare:
                prepare(a)
            a.size(w, h)
            a.idle()
            setup(a)
        t.app.size(w, h)
        t.app.idle()
        setup(t.app)
        t.n = n
        t.shoot(name, prepare=prep, scales=scales, views=[(theme, (w, h))])


def shoot_at(t, name, item, views=None, scales=(1, 2), prepare=None):
    """Screenshots with the page scrolled to `item` (an objectName)."""
    shoot_each(t, name, lambda a: scroll_to(a, item), views, scales, prepare)


def answer(app, i):
    """Presses button i of the open question (once it is fully open)."""
    app.wait("question", f"return !!App.asker && App.asker.opened && !!d.find('ask-{i}');")
    app.click(f"ask-{i}")


def ask_heading(app):
    return app.js("return App.asker && App.asker.opened ? App.asker.heading : null;")


def ask_labels(app):
    return app.js("return App.asker ? App.asker.choices.map((c) => c.label) : [];")


def open_page(app, entry):
    app.go(f"/release/{entry}", "return !!d.find('release-title') || !!d.find('entry-type');")


def view_text(app, path):
    """Opens a text file of the files table (unless open) and returns what its TextView shows."""
    row = f"d.findAll('file').find((x) => x.cells[0] === {js_str(path)})"
    if not app.js(f"const x = {row}; return !!x && !!d.within(x, 'detail');"):
        click_in(app, "file", f"x.cells[0] === {js_str(path)}", "file-view")
    return app.wait(f"the text of {path}", f"""
        const x = d.findAll('file').find((x) => x.cells[0] === {js_str(path)});
        const v = x ? d.within(x, 'detail') : null;
        return v && v.text !== '' ? v.text : null;""", 60)


def pick(app, combo, label):
    """Chooses an entry of a drop-down list as the user does: opens it, clicks the entry."""
    app.click(combo)
    app.wait("the list", f"return !!d.byText({js_str(label)});")
    app.click(text=label)
    app.idle()


VIEWS_ALL = [(th, sz) for th in ("light", "dark") for sz in ((800, 600), (1440, 900))]
VIEWS_TWO = [("light", (1440, 900)), ("dark", (800, 600))]


def check_release(t):
    st, app = t.st, t.app
    rec = st["records"]["harbor_alice"]

    def arrived():
        s = t.api(f"/api/show/{rec['entry']}")
        return len(s["versions"]) == 2 and sum(len(v["records"]) for v in s["versions"]) == 3 and len(s["notes"]) >= 5

    t.api("/api/sync", {})
    wait_api("dave's version and carol's notes on bob", arrived, 90, 1)
    open_page(app, rec["entry"])
    app.wait("versions", "return d.findAll('version').length > 0;")
    need(app.js("return d.find('release-title').text;") == "Harbor Lights", "title")
    need(app.js("return d.win.title;") == "Harbor Lights – Sazanami", "window title")
    # Versions, their flags and ranking reasons, and their records.
    vs = texts_in(app, "version")
    need(len(vs) == 2, f"{len(vs)} versions")
    need("preferred" in vs[0] and "bad rip" not in vs[0] and "bad rip" in vs[1], f"version flags {vs}")
    api_vs = t.api(f"/api/show/{rec['entry']}")["versions"]
    need([("verified" in v) for v in vs] == [bool(v["verified"]) for v in api_vs], f"verified {vs}")
    reasons = app.js("return d.findAll('reason').map((x) => x.text);")
    need(any(r.startswith("preferred by ") for r in reasons), f"reasons {reasons}")
    need(any(r.startswith("marked bad rip by ") for r in reasons), f"reasons {reasons}")
    need(app.js("return d.findAll('version-record').length;") == 3, "3 records across the versions")
    need("shown" in vs[0] and "Show" in vs[0] and "Show" in vs[1], "shown and Show")
    # Facts, corrections, tracks, notes, also on.
    texts = app.texts()
    for want in ("2003-05-14", "Tidewater Records", "CD", "Alice", "Signed by"):
        need(want in texts, f"fact {want!r} not shown")
    corr = row_cells(app, "correction")
    suggested = st["retitled_track"]["suggested"]
    need(any(suggested in r for r in corr), f"corrections {corr}")
    need(["Date", "2003", "2003-05-14"] in corr, f"date correction {corr}")
    tracks = row_cells(app, "track")
    need([r[1] for r in tracks] == ["Lamplighter's Round", "Breakwater", suggested, "Fog Signal"], f"tracks {tracks}")
    need(all(r[2] == "0:06" for r in tracks), f"lengths {tracks}")
    need(app.js("return d.findAll('note').length;") == 5, "5 notes")
    targets = [x for n in texts_in(app, "note") for x in n if x in ("this record", "this version", "version " + rec["version"][:12])]
    need("this record" in targets and "this version" in targets, f"note targets {targets}")
    need("Collected Tides" in app.js("return d.findAll('also-on-release').map((x) => x.text);"), "also on")
    # The words "version" and "record" explain themselves; Escape closes the explanation.
    app.click("version-term")
    app.wait("explanation", "return d.openPopups() === 1;")
    need(any("identified by hashes of the audio" in s for s in app.texts()), "version explanation")
    def term(a):
        a.js("d.closePopups(); return true;")
        scroll_to(a, "versions-term")
        a.click("version-term")
        a.wait("explanation", "return d.openPopups() === 1;")
    shoot_each(t, "term", term, VIEWS_TWO, scales=(1,))
    app.key("Escape")
    app.wait("closed", "return d.openPopups() === 0;")
    app.click("record-term")
    app.wait("explanation", "return d.openPopups() === 1;")
    need(any("A signed description of a release by one person" in s for s in app.texts()), "record explanation")
    app.key("Escape")
    app.wait("closed", "return d.openPopups() === 0;")
    # Fetch the cover and scans; the cover is a JPEG from the node.
    need(app.js("return d.find('fetch-pictures').text;") == "Fetch pictures", "Fetch pictures")
    app.click("fetch-pictures")
    app.wait("scans", "return d.findAll('scan').length === 2 && !d.find('fetch-pictures');", 90)
    app.idle()
    cover = st["blobs"]["harbor_alice"]["Cover.jpg"]
    need(app.js("const c = d.find('cover-picture'); return c.blob + ' ' + c.shown;") == f"{cover} true", "the cover is not shown")
    stt, ctype, body = raw(t, f"/api/image/{cover}")
    need(stt == 200 and ctype == "image/jpeg" and body[:3] == b"\xff\xd8\xff", f"cover: {stt} {ctype}")
    # The picture dialog: the cover large, then the scans with Right; Escape closes it.
    app.click("cover")
    app.wait("the picture", "const b = d.find('picture-big'); return !!b && b.shown;", 30)
    need(app.js("return d.find('picture-big').blob;") == cover, "the dialog shows another picture")
    t.shoot("picture", prepare=lambda a: (
        a.wait("scans", "return d.findAll('scan').length === 2;"), a.click("cover"),
        a.wait("the picture", "const b = d.find('picture-big'); return !!b && b.shown;")))
    app.key("Right")
    app.wait("the next picture", f"const b = d.find('picture-big'); return !!b && b.shown && b.blob !== {js_str(cover)};", 30)
    app.key("Escape")
    app.wait("closed", "return !d.find('picture-big');")
    click_in(app, "file", "x.cells[0] === 'Scans/Disc.png'", "file-open")
    app.wait("the scan", f"const b = d.find('picture-big'); return !!b && b.shown && b.blob === {js_str(st['blobs']['harbor_alice']['Scans/Disc.png'])};", 30)
    app.click("picture-close")
    app.wait("closed", "return !d.find('picture-big');")
    # A cue opens as plain text under its row, the same text as the node's; Hide closes it.
    cue = "The Lantern Keepers - Harbor Lights.cue"
    shown = view_text(app, cue)
    blob = next(f["blob"] for f in t.api(f"/api/show/{rec['entry']}")["records"][rec["entry"]]["files"] if f["path"] == cue)
    need(shown == t.api(f"/api/text/{blob}")["text"], "the cue's text differs from the node's")
    need(app.js("return d.win.activeFocusItem && d.win.activeFocusItem.text;") == "Hide", "focus left the cue's button")
    need(app.js("return d.findAll('file').find((x) => x.cells[0].endsWith('.log')).cells[3].to;") == f"/log/{rec['entry']}", "log row")
    t.guard()
    shoot_at(t, "release", "release-head")
    shoot_at(t, "release-versions", "versions-term", VIEWS_TWO)
    shoot_at(t, "release-files", "files", VIEWS_TWO, prepare=lambda a: (
        a.wait("files", "return d.findAll('file').length > 0;"), view_text(a, cue)))
    click_in(app, "file", f"x.cells[0] === {js_str(cue)}", "file-view")
    app.wait("hidden", "return !d.find('detail');")
    # A note: a preferred version, as bob, shown with its target; retracted after the question (Escape keeps it).
    pick(app, "note-kind", "Preferred version")
    need(app.js("return d.find('note-kind').value;") == "preferred", "kind")
    app.fill("note-input", "Clean rip, quiet pressing.")
    need(app.js("return d.find('note-publish').text;") == "Publish", "Publish")
    app.click("note-publish")
    app.wait("the note", "return d.findAll('note-text').some((x) => x.text === 'Clean rip, quiet pressing.');", 30)
    bob = st["nodes"]["bob"]["key"]
    mine = [n for n in t.api(f"/api/show/{rec['entry']}")["notes"] if n["author"]["key"] == bob]
    need(len(mine) == 1 and mine[0]["kind"] == "preferred" and mine[0]["target"] == {"version": rec["version"]}, f"note {mine}")
    row = texts_in(app, "note")[0]
    need(row[:2] == ["Preferred", "this version"] and "Retract" in row, f"note row {row}")
    need(app.js("return d.find('note-input').text;") == "", "the note's text stays in the box")
    click_in(app, "note", "d.within(x, 'note-text') && d.within(x, 'note-text').text === 'Clean rip, quiet pressing.'", "retract")
    app.wait("question", "return !!App.asker && App.asker.opened && !!d.find('ask-0');")
    need(ask_heading(app) == "Retract this note?" and ask_labels(app) == ["Retract", "Cancel"], "retract question")
    app.key("Escape")
    app.wait("closed", "return !d.find('ask-0');")
    need(app.js("return d.findAll('note').length;") == 6, "Escape retracted the note")
    click_in(app, "note", "d.within(x, 'note-text') && d.within(x, 'note-text').text === 'Clean rip, quiet pressing.'", "retract")
    answer(app, 0)
    app.wait("retracted", "return d.findAll('note').length === 5;", 30)
    # Another record of the version, then an entry that is not a release.
    app.click("show-record")
    app.wait("another record", f"return App.path !== {js_str('/release/' + rec['entry'])} && !!d.find('release-title') && App.inflight === 0;")
    other = app.js("return App.path;").split("/")[-1]
    need(other in (st["records"]["harbor_alice_dave"]["entry"], st["records"]["harbor_dave"]["entry"]), f"Show opened {other}")
    note = t.api(f"/api/show/{rec['entry']}")["notes"][0]["id"]
    open_page(app, note)
    need(app.js("return d.find('entry-type').text;") == "note" and "Entry" in app.texts(), "entry view")
    t.guard()
    return ("release: 2 versions (preferred, bad rip) with reasons and 3 records, facts, corrections, tracks, 5 notes, "
            "also on, terms; pictures fetched (cover JPEG) and shown in the dialog; cue shown as the node's text; "
            "a preferred-version note published and retracted after the question; another record; an entry")


def check_log(t):
    st, app = t.st, t.app
    rec = st["records"]["harbor_alice"]
    app.go(f"/log/{rec['entry']}", "return !!d.find('log-text') && d.find('log-text').text !== '';")
    need(app.js("return d.win.title;") == "Log · Harbor Lights – Sazanami", "window title")
    checks = row_cells(app, "check")
    results = [r[4]["text"] for r in checks]
    need(len(checks) == 8 and all(x == "match" for x in results), f"checks {results}")
    texts = app.texts()
    for want in ("EAC 1.3", "100", "none", "yes", "Harbor Lights · The Lantern Keepers"):
        need(want in texts, f"{want!r} not shown")
    # A value jumps to its line in the text, with the text in view.
    log = app.js("return d.find('log-text').shown.split('\\n');")
    for i in (0, 7):
        r = checks[i]
        app.js(f"d.click(d.findAll('check-line')[{i}]); return true;")
        n = app.wait("the line", "const v = d.find('log-text'); return v.marked > 0 ? v.marked : null;")
        line = log[n - 1]
        need(r[2]["text"] in line and (r[1].startswith("AccurateRip") or r[1].lower() in line.lower()), f"check {r[:3]}: line {n} {line!r}")
        need(r[1] != "Copy CRC" or "Copy CRC" in line, f"{line!r} is not the Copy CRC line")
        seen = app.js("""const v = d.find('log-text'); const pg = d.find('page').item;
            const top = v.mapToItem(pg, 0, 0).y; const f = v.contentItem;
            const e = d.all(v).find((i) => typeof i.positionToRectangle === 'function');
            const r = e.positionToRectangle(v.starts[v.marked - 1]);
            return top >= -1 && top < pg.height - 60 && r.y >= f.contentY && r.y + r.height <= f.contentY + f.height;""")
        need(seen, f"line {n} not in view")
    need(app.js("return d.find('log-text').marked;") > 60, "the last check is not far down")
    # Lines for deductions (none in the seeded logs): a track's, and one named by its first words.
    found = app.js("""const pg = d.find('page').item;
        const ls = pg.linesOf('Read mode : Secure\\nDefeat audio cache      : No\\n\\nTrack  3\\n\\n  Copy CRC 0000\\nTrack  4\\n');
        return [pg.deductionLine(ls, 'Track 3: Suspicious position(s) found (-20 points)'),
                pg.deductionLine(ls, 'Defeat audio cache should be Yes (-10 points)'),
                pg.deductionLine(ls, '[Notice] Something else entirely'), pg.checkLine(ls, 4, 'Copy CRC', '0000'),
                pg.checkLine(ls, 3, 'Copy CRC', '0000')];""")
    need(found == [4, 2, 0, 6, 6], f"deduction and check lines {found}")
    t.guard()
    def last_check(a):
        a.wait("log", "return d.findAll('check-line').length === 8;")
        a.js("d.click(d.findAll('check-line')[7]); return true;")
        a.wait("the line", "return d.find('log-text').marked > 80;")
    shoot_each(t, "log", last_check)
    # The hostile log: names and text shown as text.
    h = st["hostile_by_field"]
    app.go(f"/log/{st['records']['hostile']['entry']}", "return !!d.find('log-text') && d.find('log-text').text !== '';")
    need(h["log_line"] in app.js("return d.find('log-text').text;"), "hostile log line")
    need(app.js("return d.find('log-release').text;") == h["album"] + " · " + h["artist"], "hostile names")
    need([r[4]["text"] for r in row_cells(app, "check")] == ["match"] * 6, "hostile checks")
    t.guard()
    t.shoot("log-hostile", views=VIEWS_TWO, scales=(1,))
    return f"log: {len(checks)} checks match; a value opens its line in the text (in view); hostile log shown as text"


def check_hostile_release(t):
    st, app = t.st, t.app
    h = st["hostile_by_field"]
    rec = st["records"]["hostile"]
    open_page(app, rec["entry"])
    need(app.js("return d.find('release-title').text;") == h["album"], "album")
    need(app.js("return d.find('release-artist').text;") == h["artist"], "artist")
    tracks = [r[1] for r in row_cells(app, "track")]
    need(h["track1"] in tracks and h["track2"] in tracks, f"tracks {tracks}")
    texts = app.texts()
    for k in ("album", "artist", "track1", "track2"):
        need(h[k] in texts, f"{k} not shown as text")
    need(h["album"] + " – Sazanami" == app.js("return d.win.title;"), "window title")
    # Pictures: the scan is a JPEG; the cover's bytes are HTML: refused by the node (415), a placeholder shows.
    app.click("fetch-pictures")
    app.wait("scans", "return d.findAll('scan').length === 1 && !d.find('fetch-pictures');", 90)
    app.idle()
    fake = st["blobs"]["hostile"]["folder.png"]
    stt, ctype, _ = raw(t, f"/api/image/{fake}")
    need(stt == 415 and not ctype.startswith("text/html"), f"fake PNG: {stt} {ctype}")
    need(app.js("const c = d.find('cover-picture'); return [c.blob, c.shown, d.all(c).some((i) => i.status === 'error')];") == [fake, False, True],
         "the fake cover is not refused")
    # Cue, playlist and notes file shown as text.
    notes = [p for p in st["hostile_import"]["mapped_names"].values() if p.endswith(".txt")][0]
    shown = [view_text(app, name) for name in ("Tag Soup.m3u", "rip.cue", notes)]
    need(h["m3u_line"] in shown[0] and h["cue_line"] in shown[1] and "<b>bold</b>" in shown[2], f"texts {shown}")
    need(any(r[0] == notes for r in row_cells(app, "file")), "the notes file's name")
    # A hostile note of bob's own: shown as text, then retracted.
    evil = '<img src=x onerror="window.__pwned=9"><a href="javascript:alert(7)">x</a>'
    app.fill("note-input", evil)
    app.click("note-publish")
    app.wait("the note", f"return d.findAll('note-text').some((x) => x.text === {js_str(evil)});", 30)
    need(evil in app.texts(), "the note is not shown as text")
    t.guard()
    shoot_at(t, "release-hostile", "release-head", VIEWS_ALL, scales=(1,))
    shoot_at(t, "release-hostile-files", "files", VIEWS_TWO, scales=(1,))
    click_in(app, "note", f"d.within(x, 'note-text') && d.within(x, 'note-text').text === {js_str(evil)}", "retract")
    answer(app, 0)
    app.wait("retracted", "return !d.findAll('note-text').some((x) => x.text.includes('__pwned=9'));", 30)
    need(not any(n.get("text") == evil for n in t.api(f"/api/show/{rec['entry']}")["notes"]), "not retracted")
    t.guard()
    return ("hostile release: names, RTL/zalgo/emoji title shown as text; cue/m3u/txt as text; fake PNG refused (415), "
            "placeholder shown; own hostile note shown as text and retracted")


def check_downloads(t):
    st, app = t.st, t.app
    out = t.scratch / "app-downloads"
    if out.exists():
        shutil.rmtree(out)
    jobs = lambda: t.api("/api/downloads")["downloads"]  # noqa: E731
    # Escape closes the dialog.
    tides = st["records"]["tides"]
    open_page(app, tides["entry"])
    app.click("download")
    app.wait("the dialog", "return !!d.find('dl-start');")
    app.key("Escape")
    app.wait("closed", "return !d.find('dl-start');")
    # One track, no extras, to a folder of its own.
    app.click("download")
    app.wait("the dialog", "return !!d.find('dl-start');")
    need(app.js("return d.win.activeFocusItem === d.find('dl-to');"), "Save to has not the focus")
    t.shoot("download-dialog", prepare=lambda a: (
        a.wait("page", "return !!d.find('download');"), a.click("download"), a.wait("the dialog", "return !!d.find('dl-start');")))
    app.fill("dl-to", str(out / "one"))
    pick(app, "dl-extras", "None")
    need(app.js("return d.find('dl-extras').value;") == "none", "extras")
    app.click("dl-all-tracks")
    need(app.js("return d.findAll('dl-track').every((x) => !x.checked);"), "All tracks did not clear the tracks")
    app.click("dl-track", index=0)
    need(not app.js("return d.find('dl-all-tracks').checked;"), "All tracks with one track")
    app.click("dl-start")
    app.wait("downloads", "return App.path === '/downloads' && d.findAll('download').length > 0;", 30)
    job = wait_api("the Collected Tides download", lambda: next((j for j in jobs() if j.get("record") == tides["entry"] and j["state"] == "done"), None), 120)
    need(job["chosen"] == ["1.1"] and job["extras"] == "none", f"job choices {job['chosen']} {job['extras']}")
    files = [p for p in (out / "one").rglob("*") if p.is_file()]
    need(len(files) == 1 and files[0].suffix == ".flac", f"written: {files}")
    app.wait("done shown", f"return d.findAll('download').some((x) => x.job.record === {js_str(tides['entry'])} && x.job.state === 'done');", 15)
    # A ZIP, as published: the other choices are off.
    harbor = st["records"]["harbor_alice"]
    open_page(app, harbor["entry"])
    app.click("download")
    app.wait("the dialog", "return !!d.find('dl-start');")
    app.fill("dl-to", str(out / "zip"))
    app.click("dl-zip")
    need(app.js("return ['dl-extras', 'dl-name', 'dl-all-tracks', 'dl-embed', 'dl-corr'].every((n) => !d.find(n).enabled) && d.find('dl-to').enabled;"),
         "ZIP leaves other choices enabled")
    app.click("dl-start")
    app.wait("downloads", "return App.path === '/downloads';", 30)
    wait_api("the ZIP", lambda: next((j for j in jobs() if j.get("record") == harbor["entry"] and j["state"] == "done"), None), 120)
    zips = list((out / "zip").rglob("*.zip"))
    need(len(zips) == 1, f"zip: {zips}")
    # A slow download from carol: progress, then cancelled after the question (Escape keeps it first).
    long_rec = st["records"]["long"]
    open_page(app, long_rec["entry"])
    app.click("download")
    app.wait("the dialog", "return !!d.find('dl-start');")
    app.fill("dl-to", str(out / "long"))
    app.key("Return")
    app.wait("downloads", "return App.path === '/downloads';", 30)
    wait_api("progress", lambda: any(j.get("record") == long_rec["entry"] and j["state"] == "running" and j.get("bytes_done", 0) > 0 for j in jobs()), 60)
    match = f"x.job.record === {js_str(long_rec['entry'])}"
    app.wait("progress shown", f"""const x = d.findAll('download').find((x) => {match});
        const b = x ? d.within(x, 'download-progress') : null; return !!b && b.value > 0;""", 15)
    time.sleep(1.2)
    t.shoot("downloads")
    title = next(j for j in jobs() if j.get("record") == long_rec["entry"])["title"]
    need("Long Crossing" in title, f"job title {title}")
    click_in(app, "download", match, "download-cancel")
    app.wait("question", "return !!App.asker && App.asker.opened && !!d.find('ask-0');")
    need(ask_heading(app) == f"Cancel the download of {title}?", f"question {ask_heading(app)}")
    need(ask_labels(app) == ["Cancel download", "Keep downloading"], f"cancel buttons {ask_labels(app)}")
    t.shoot("cancel-question", views=VIEWS_TWO, prepare=lambda a: (
        a.wait("row", f"return d.findAll('download').some((x) => {match} && !!d.within(x, 'download-cancel'));"),
        click_in(a, "download", match, "download-cancel"), a.wait("question", "return !!App.asker && App.asker.opened && !!d.find('ask-0');")))
    app.key("Escape")
    app.wait("closed", "return !d.find('ask-0');")
    time.sleep(1.5)
    need(any(j.get("record") == long_rec["entry"] and j["state"] == "running" for j in jobs()), "Escape cancelled the download")
    click_in(app, "download", match, "download-cancel")
    answer(app, 0)
    wait_api("the cancel", lambda: any(j.get("record") == long_rec["entry"] and j["state"] == "cancelled" for j in jobs()), 30)
    app.wait("cancelled shown", f"""const x = d.findAll('download').find((x) => {match});
        return !!x && d.within(x, 'download-state').text === 'cancelled' && !d.within(x, 'download-cancel');""", 15)
    t.guard()
    t.shoot("downloads-done", views=VIEWS_TWO)
    return "downloads: one track without extras to a chosen folder (1 FLAC); a ZIP as published; a slow one cancelled after Escape kept it"
