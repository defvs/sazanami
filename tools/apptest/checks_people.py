"""Checks of the import review, the following page, key pages and the identity page."""

import time

from checks_core import QT_CONTROL, click_in, js_str
from driver import Fail, need

REVIEW = "The record you are about to sign, as read from your files."
# Secondary shots: fewer views.
FEW = [("light", (1440, 900)), ("dark", (800, 600))]


def texts_in(app, name, match_js="true"):
    """The texts shown inside the first `name` item for which `match_js` (with `x` the item) is true."""
    return app.js(f"""
        const x = d.findAll({js_str(name)}).find((x) => {match_js});
        return x ? d.all(x).filter((it) => typeof it.text === 'string' && it.text !== '' && d.shown(it)).map((it) => it.text) : null;""")


def text_of(app, name):
    return app.js(f"const x = d.find({js_str(name)}); return x ? x.text : null;")


def to_top(app):
    app.js("const p = d.find('page').item; if (p) p.contentY = 0; return true;")


def scroll_to(app, name):
    """Scrolls the page so that the first `name` item is at the top."""
    app.js(f"""
        const p = d.find('page').item, x = d.find({js_str(name)});
        if (p && x) p.contentY = Math.max(0, Math.min(x.mapToItem(p.contentItem, 0, 0).y - 8, p.contentHeight - p.height));
        return true;""")


def review_ready(app, timeout=90):
    """Waits for the import review to be read; returns the import's number."""
    app.wait("the import review", "return /^\\/import\\/\\d+$/.test(App.path) && !!d.find('import-sign');", timeout)
    app.idle()
    return app.js("return App.path.split('/').pop();")


def review_path(t, path):
    app = t.app
    app.go("/files", "return !!d.find('import-path');")
    app.fill("import-path", path)
    app.click("import-review")
    return review_ready(app)


def ask_open(app):
    app.wait("the question", "return !!d.find('ask-0');")
    return app.js("return [App.asker.heading, App.asker.choices.map((c) => c.label), [d.find('ask-0').text, d.find('ask-1') ? d.find('ask-1').text : null]];")


def ask_closed(app):
    app.wait("the question closed", "return !d.find('ask-0') && d.openPopups() === 0;")


def check_import(t):
    """Import review of the rip in the unshared library folder: files, roles, findings and the jump to the log line,
    drop and undo, a field corrected; Sign asks the share question (Escape first, then Share)."""
    st, app = t.st, t.app
    my_rip = st["paths"]["my_rip"]
    inbox = st["paths"]["bob_inbox"]
    app.go("/", f"return d.findAll('candidate').some((x) => x.cand.path === {js_str(my_rip)});")
    click_in(app, "candidate", f"x.cand.path === {js_str(my_rip)}", "import")
    iid = review_ready(app)
    t.guard()
    need(text_of(app, "import-lead") == REVIEW, "the review's line")
    warn = text_of(app, "import-warn")
    need(warn == f"The library folder {inbox} is not shared: others cannot download this release.", f"warning: {warn}")
    need(text_of(app, "import-sign") == "Sign", "Sign label")

    # Files with their roles, and the findings, as the daemon has them.
    v = t.api(f"/api/import/{iid}")
    roles = app.js("return App.roles;")
    files = [f for f in v["files"] if f["path"]]
    need(app.js("return d.findAll('import-file').length;") == len(files), "files listed")
    for f in files:
        shown = texts_in(app, "import-file", f"x.f.path === {js_str(f['path'])}") or []
        need(f["path"] in shown and roles.get(f["role"], f["role"]) in shown, f"{f['path']}: {shown}")
    need(app.js("return d.findAll('finding').length;") == len(v["findings"]), "findings listed")
    shown = app.texts()
    for f in v["findings"]:
        need(f["message"] in shown, f"finding not shown: {f['message']}")

    # Drop the notes file.
    notes = "x.f.path === 'rip notes.txt'"
    click_in(app, "import-file", notes, "file-drop")
    app.wait("dropped", f"return d.findAll('import-file').some((x) => {notes} && x.f.dropped && d.within(x, 'file-path').font.strikeout"
                        " && d.within(x, 'file-drop').text === 'Undo');")
    v = t.api(f"/api/import/{iid}")
    need(any(f["path"] == "rip notes.txt" and f["dropped"] for f in v["files"]), "drop not applied")

    # A finding opens the log at its line.
    jump = text_of(app, "finding-line")
    if jump:
        # By keyboard: a link clicked offscreen stays hovered (underlined) in the screenshots.
        app.cmd({"cmd": "focus", "name": "finding-line"})
        app.key("Return")
        file, line = jump.rsplit(":", 1)
        app.wait("the marked line", f"""
            const x = d.findAll('import-file').find((x) => x.f.path === {js_str(file)});
            const tv = x && d.within(x, 'file-text');
            if (!tv || tv.marked !== {int(line)}) return false;
            const y = tv.mapToItem(null, 0, 0).y;
            return y >= 0 && y < d.win.height;""")
        opened = f"a finding opened {file} at line {line}"
    else:
        click_in(app, "import-file", "x.f.path.endsWith('.log')", "file-view")
        app.wait("the log", "return !!d.find('file-text');")
        opened = "no finding points into a text: the log opened with View"
    t.guard()

    # Correct a field: Escape leaves it, Return saves it.
    label = (v["release"].get("label") or "")
    app.click("import-edit")
    app.wait("the fields", "return !!d.find('field-label') && d.win.activeFocusItem === d.find('field-title');")
    need(text_of(app, "field-title") == v["release"]["title"], "title field")
    app.fill("field-label", "Quayside Tapes")
    app.key("Escape")
    app.wait("fields closed", "return !d.find('field-label') && d.win.activeFocusItem === d.find('import-edit');")
    need((t.api(f"/api/import/{iid}")["release"].get("label") or "") == label, "Escape saved the field")
    app.click("import-edit")
    app.wait("the fields", "return !!d.find('field-label');")
    t.shoot("import-edit", views=FEW, prepare=lambda a: (
        a.wait("review", "return !!d.find('import-edit');"), a.click("import-edit"), a.wait("fields", "return !!d.find('field-label');")))
    app.fill("field-label", "Quayside Tapes")
    app.key("Return")
    app.wait("saved", "return !d.find('field-label') && d.texts().includes('Quayside Tapes');")
    need(t.api(f"/api/import/{iid}")["release"].get("label") == "Quayside Tapes", "the label was not set")

    to_top(app)
    # The second app still has the fields open from the shot above.
    t.shoot("import-review", prepare=lambda a: (
        a.wait("review", "return !!d.find('import-sign');"),
        a.js("const c = d.find('import-cancel'); if (c) d.click(c); return true;"),
        a.wait("fields closed", "return !d.find('field-label');"), to_top(a)))

    # Undo the drop.
    click_in(app, "import-file", notes, "file-drop")
    app.wait("undone", f"return d.findAll('import-file').some((x) => {notes} && !x.f.dropped && d.within(x, 'file-drop').text === 'Drop');")
    need(any(f["path"] == "rip notes.txt" and not f["dropped"] for f in t.api(f"/api/import/{iid}")["files"]), "undo not applied")

    # Sign: the share question names the folder. Escape keeps the review; Share shares the folder and signs.
    app.click("import-sign")
    q, labels, buttons = ask_open(app)
    need(q == f"Share the library folder {inbox}?", f"share question: {q}")
    need(labels == ["Share", "Don’t share"] and buttons == labels, f"share buttons: {labels} {buttons}")
    t.guard()
    t.shoot("share-question", views=FEW, prepare=lambda a: (
        a.wait("review", "return !!d.find('import-sign');"), a.click("import-sign"), a.wait("question", "return !!d.find('ask-0');")))
    app.key("Escape")
    ask_closed(app)
    time.sleep(0.5)
    need(app.js("return App.path;") == f"/import/{iid}", "Escape left the review")
    need(t.api(f"/api/import/{iid}")["state"] == "ready", "Escape signed anyway")
    need(not next(f["shared"] for f in t.api("/api/library")["folders"] if f["path"] == inbox), "Escape shared the folder")
    app.click("import-sign")
    ask_open(app)
    app.click("ask-0")
    app.wait("the release", "return /^\\/release\\/[0-9a-f]{64}$/.test(App.path);", 60)
    entry = app.js("return App.path.split('/').pop();")
    folders = t.api("/api/library")["folders"]
    need(any(f["path"] == inbox and f["shared"] for f in folders), "inbox not shared after Share")
    need(t.api(f"/api/show/{entry}")["record"] == entry, "signed record missing")
    need(t.api(f"/api/import/{iid}")["state"] == "signed", "import not signed")
    return (f"import: {len(files)} files with roles, {len(v['findings'])} findings; {opened}; drop/undo applied; "
            f"label corrected (Escape kept it); '{q}': Escape kept the review, Share shared the folder; record {entry[:12]} signed")


def check_import_outside(t):
    """A rip outside every library folder, by path: the warning, the share question, Escape, then Don't share."""
    st, app = t.st, t.app
    second = st["paths"]["second_rip"]
    iid = review_path(t, second)
    warn = text_of(app, "import-warn")
    need(warn == f"{second} is not in a library folder: others cannot download this release.", f"warning: {warn}")
    app.click("import-sign")
    q, labels, _ = ask_open(app)
    need(q == f"Share {second} as a new library folder?", f"share question: {q}")
    need(labels == ["Share", "Don’t share"], f"share buttons: {labels}")
    app.key("Escape")
    ask_closed(app)
    time.sleep(0.5)
    need(app.js("return App.path;") == f"/import/{iid}", "Escape left the review")
    need(t.api(f"/api/import/{iid}")["state"] == "ready", "Escape signed anyway")
    app.click("import-sign")
    ask_open(app)
    app.click("ask-1")
    app.wait("the release", "return /^\\/release\\/[0-9a-f]{64}$/.test(App.path);", 60)
    folders = t.api("/api/library")["folders"]
    need(not any(f["path"] == second for f in folders), "Don't share added the folder")
    need(t.api(f"/api/import/{iid}")["state"] == "signed", "import not signed")
    return f"import outside the library: '{q}', Escape kept the review, Don't share signed without adding the folder"


def check_import_hostile(t):
    """Review (not sign) alice's hostile folder: names, file names, texts and fields stay text; Discard asks first."""
    st, app = t.st, t.app
    h = st["hostile_by_field"]
    iid = review_path(t, st["paths"]["hostile"])
    t.guard()
    need(text_of(app, "import-title") == h["album"], f"album: {text_of(app, 'import-title')!r}")
    need(text_of(app, "import-artist") == h["artist"], f"artist: {text_of(app, 'import-artist')!r}")
    paths = app.js("return d.findAll('file-path').map((x) => x.text);")
    mapped = list(st["hostile_import"]["mapped_names"].values())
    for m in mapped:
        need(m in paths, f"{m!r} not listed: {paths}")
    n = app.js("const b = d.findAll('file-view'); for (const x of b) x.clicked(); return b.length;")
    need(n > 0, "no text to view")
    app.wait("the texts", f"return d.findAll('file-text').length === {n};")
    shown = "\n".join(app.js("return d.findAll('file-text').map((x) => x.text);"))
    for k in ("log_line", "cue_line"):
        need(h[k] in shown, f"{k} not shown as text")
    t.guard()
    scroll_to(app, "import-file")
    t.shoot("import-hostile-files", views=FEW, prepare=lambda a: (
        a.wait("review", "return !!d.find('import-sign');"),
        a.js("for (const b of d.findAll('file-view')) b.clicked(); return true;"),
        a.wait("the texts", f"return d.findAll('file-text').length === {n};"), a.idle(), scroll_to(a, "import-file")))
    to_top(app)
    t.shoot("import-hostile", views=FEW, prepare=lambda a: (a.wait("review", "return !!d.find('import-sign');"), to_top(a)))
    # The fields hold the names as they are.
    app.click("import-edit")
    app.wait("the fields", "return !!d.find('field-title');")
    need(text_of(app, "field-title") == h["album"] and text_of(app, "field-artist") == h["artist"], "fields")
    app.click("import-cancel")
    app.wait("fields closed", "return !d.find('field-title');")
    t.guard()
    app.click("import-discard")
    q, labels, _ = ask_open(app)
    need(q == "Discard this import?" and labels == ["Discard", "Cancel"], f"discard question: {q} {labels}")
    app.click("ask-0")
    app.wait("files", "return App.path === '/files';", 30)
    try:
        state = t.api(f"/api/import/{iid}").get("state")
    except Fail:
        state = "gone"
    need(state != "ready", f"import still {state}")
    return (f"hostile review: album, artist, {len(mapped)} mapped file names, log and cue lines and the fields shown "
            "as text; discarded after the question")


def term_pops(app, word, item_js):
    """Clicks the term found by `item_js` and checks its explanation shows; closes it with Escape."""
    ok = app.js(f"const it = {item_js}; if (!it) return false; d.click(it); return true;")
    need(ok, f"no {word} term")
    app.wait(f"the {word} explanation", f"return d.texts().includes(App.terms[{js_str(word)}][1]);")
    app.key("Escape")
    app.wait("closed", f"return !d.texts().includes(App.terms[{js_str(word)}][1]);")


def check_follow(t):
    """An unknown key's page; following alice and carol by link on the Following page; the priority order."""
    st, app = t.st, t.app
    mallory = st["mallory_key"]
    app.go(f"/key/{mallory}", "return !!d.find('key-name');")
    k = t.api(f"/api/key/{mallory}")
    need(text_of(app, "key-name") == (k.get("name") or k["fp"]), "mallory's name")
    need(text_of(app, "key-follow") == "Follow" and text_of(app, "key-trust") == "Trust" and text_of(app, "key-block") == "Block",
         "mallory's buttons")
    term_pops(app, "unknown", "d.all().find((x) => x.word === 'unknown' && d.shown(x))")
    t.guard()
    t.shoot("key-unknown")

    for who in ("alice", "carol"):
        key = st["nodes"][who]["key"]
        app.go("/following", "return !!d.find('follow-key');")
        app.fill("follow-key", st["nodes"][who]["link"])
        app.click("follow")
        app.wait(f"{who}'s page", f"return App.path === '/key/{key}' && !!d.find('key-follow') && d.find('key-follow').text === 'Unfollow';", 60)
    harbor = st["records"]["harbor_alice"]
    deadline = time.time() + 90
    while not any(r["version"] == harbor["version"] for r in t.api("/api/releases?limit=500")["releases"]):
        if time.time() > deadline:
            raise Fail("alice's records did not arrive")
        time.sleep(1)
    while len(t.api(f"/api/show/{harbor['entry']}")["notes"]) < 5:
        if time.time() > deadline:
            raise Fail("carol's notes did not arrive")
        time.sleep(1)

    alice, carol = st["nodes"]["alice"]["key"], st["nodes"]["carol"]["key"]
    keys = [alice, carol]
    app.go("/following", "return d.findAll('followed').length === 2;")
    order = lambda: [f["key"] for f in t.api("/api/follows")["following"]]  # noqa: E731
    need(order() == keys, f"order {order()}")
    need(app.js("return d.findAll('followed').map((x) => x.a.key);") == keys, "rows not in order")
    need(not app.js("return d.findAll('followed')[0] && d.within(d.findAll('followed')[0], 'move-up').enabled;"), "first row can move up")
    click_in(app, "followed", "x.index === 0", "move-down")
    app.wait("the new order", f"return d.findAll('followed').map((x) => x.a.key).join() === {js_str(','.join(keys[::-1]))};")
    need(order() == keys[::-1], f"order {order()}")
    first = texts_in(app, "followed", "x.index === 0") or []
    need(st["hostile_by_field"]["carol_name"] in first, f"first row: {first}")
    # The focus follows alice, moved down: Return moves her back up.
    need(app.js("const f = d.win.activeFocusItem; return !!f && f.objectName === 'move-up' && d.findAll('followed')[1].a.key === "
                f"{js_str(alice)} && d.within(d.findAll('followed')[1], 'move-up') === f;"), "focus not on alice's Move up")
    t.guard()
    t.shoot("following", prepare=lambda a: a.wait("rows", "return d.findAll('followed').length === 2;"))
    app.key("Return")
    app.wait("the old order", f"return d.findAll('followed').map((x) => x.a.key).join() === {js_str(','.join(keys))};")
    need(order() == keys, f"order {order()}")
    return "unknown key page (mallory); followed alice and carol by link; moved down with a click and back with Return (checked in /api/follows)"


def check_curator(t):
    """Carol's page: her hostile name and about as text, the URL in it not a link; trusts and blocks on the Following
    page; trust and block by key there, then undone."""
    st, app = t.st, t.app
    h = st["hostile_by_field"]
    carol = st["nodes"]["carol"]["key"]
    app.go(f"/key/{carol}", "return !!d.find('key-name') && !!d.find('key-trusts');")
    need(text_of(app, "key-name") == h["carol_name"], f"carol's name: {text_of(app, 'key-name')!r}")
    need(text_of(app, "key-about") == h["carol_about"], "carol's about")
    need(not app.js("return d.all().some((x) => x.to !== undefined && typeof x.text === 'string' && x.text.includes('example.com'));"),
         "the URL in the about is a link")
    need(text_of(app, "key-follow") == "Unfollow", "carol not followed")
    dave = st["nodes"]["dave"]["key"]
    mallory = st["mallory_key"]
    need(app.js(f"return d.find('key-trusts').authors.map((a) => a.key).join() === {js_str(dave)};"), "carol's trusts")
    need(app.js(f"return d.find('key-blocks').authors.map((a) => a.key).join() === {js_str(mallory)};"), "carol's blocks")
    t.guard()
    t.shoot("key-curator", prepare=lambda a: a.wait("page", "return !!d.find('key-trusts');"))

    app.go("/following", "return d.findAll('trusted-row').length > 0;")
    need(app.js(f"return d.findAll('trusted-row').some((x) => x.a.key === {js_str(dave)} && x.authors.some((a) => a.key === {js_str(carol)}));"),
         "dave trusted by carol")
    need(app.js(f"return d.findAll('blocked-row').some((x) => x.a.key === {js_str(mallory)} && x.authors.some((a) => a.key === {js_str(carol)}));"),
         "mallory blocked by carol")
    term_pops(app, "trusted", "d.all().find((x) => x.word === 'trusted' && x.text === 'Trusted' && d.shown(x))")
    need(text_of(app, "own-heading") == "Your trusts and blocks", "own heading")
    erin = st["nodes"]["erin"]["key"]
    own = lambda: t.api("/api/follows")["own"]  # noqa: E731
    app.fill("register-key", st["nodes"]["erin"]["link"])
    app.click("register-trust")
    app.wait("erin trusted", f"return d.findAll('own-trusted').some((x) => x.a.key === {js_str(erin)});")
    need([a["key"] for a in own()["trusts"]] == [erin], f"trusts {own()['trusts']}")
    app.fill("register-key", mallory)
    app.click("register-block")
    app.wait("mallory blocked", f"return d.findAll('own-blocked').some((x) => x.a.key === {js_str(mallory)});")
    need([a["key"] for a in own()["blocks"]] == [mallory], f"blocks {own()['blocks']}")
    t.guard()
    t.shoot("following-own", views=FEW, prepare=lambda a: a.wait("rows", "return d.findAll('own-blocked').length > 0;"))
    click_in(app, "own-trusted", f"x.a.key === {js_str(erin)}", "untrust")
    app.wait("untrusted", "return d.findAll('own-trusted').length === 0;")
    click_in(app, "own-blocked", f"x.a.key === {js_str(mallory)}", "unblock")
    app.wait("unblocked", "return d.findAll('own-blocked').length === 0;")
    need(not own()["trusts"] and not own()["blocks"], f"own left {own()}")
    return "curator page: hostile name and about as text, no link; dave trusted and mallory blocked by carol listed; erin trusted and mallory blocked by key, then undone"


def check_second_identity(t):
    """The identity page; Copy; acting as Night Choir from there (the side bar follows) for the profile and a trust,
    checked through the API; back to Bob from the side bar."""
    st, app = t.st, t.app
    night = st["night_choir"]["key"]
    bob = st["nodes"]["bob"]["key"]
    erin = st["nodes"]["erin"]["key"]
    app.go("/identity", "return d.findAll('identity').length === 2 && !!d.find('follow-link');")
    link = t.api("/api/link")["link"]
    need(text_of(app, "follow-link") == link, "follow link")
    need(app.js("return d.findAll('device').length;") == len(t.api("/api/devices")["devices"]), "devices")
    t.guard()
    t.shoot("identity", prepare=lambda a: a.wait("page", "return !!d.find('follow-link');"))

    # Copy puts the link on the clipboard: paste it into the search field.
    app.click("copy-link")
    app.wait("copied", "return d.find('copy-link').text === 'Copied';")
    app.cmd({"cmd": "focus", "name": "search"})
    app.js("const f = d.find('search'); f.selectAll(); f.remove(0, f.length); return true;")
    app.key("V", QT_CONTROL)
    pasted = text_of(app, "search")
    app.js("const f = d.find('search'); f.selectAll(); f.remove(0, f.length); return true;")
    need(pasted == link, f"pasted {pasted!r}")

    click_in(app, "identity", f"x.i.key === {js_str(night)}", "identity-sign-as")
    app.wait("acting as Night Choir", f"return App.actAs === {js_str(night)} && d.find('profile-save').text === 'Save as Night Choir';")
    need(app.js("return d.find('sign-as').displayText;") == "Night Choir", "the side bar's Sign as")
    need(app.js(f"return d.findAll('identity').filter((x) => !!d.within(x, 'identity-signing')).map((x) => x.i.key).join() === {js_str(night)};"),
         "signing badge")
    need(text_of(app, "follow-link") == st["night_choir"]["link"], "Night Choir's follow link")
    app.fill("profile-about", "Sings at night.")
    app.click("profile-save")
    deadline = time.time() + 15
    while (t.api(f"/api/profile?as={night}") or {}).get("about") != "Sings at night.":
        if time.time() > deadline:
            raise Fail("Night Choir's profile not saved")
        time.sleep(0.3)
    need((t.api("/api/profile") or {}).get("about") in (None, ""), "the main identity's profile changed")
    app.wait("page again", "return !!d.find('profile-save') && d.find('profile-save').text === 'Save as Night Choir' && d.find('profile-save').enabled;")
    t.guard()
    t.shoot("identity-second", views=FEW, prepare=lambda a: a.wait("page", "return !!d.find('profile-save');"))

    app.go(f"/key/{erin}", "return !!d.find('key-trust') && d.find('key-trust').text === 'Trust as Night Choir';")
    app.click("key-trust")
    app.wait("trusted", "return d.find('key-trust').text === 'Untrust as Night Choir';")
    own = t.api(f"/api/follows?as={night}")["own"]
    need([a["key"] for a in own["trusts"]] == [erin], f"Night Choir trusts {own['trusts']}")
    need(not t.api("/api/follows")["own"]["trusts"], "the main identity trusts erin")
    t.guard()
    t.shoot("key-as-second", views=FEW, prepare=lambda a: a.wait("page", "return !!d.find('key-trust');"))
    app.click("key-trust")
    app.wait("untrusted", "return d.find('key-trust').text === 'Trust as Night Choir';")
    need(not t.api(f"/api/follows?as={night}")["own"]["trusts"], "Night Choir still trusts erin")

    # Back to Bob from the side bar.
    app.cmd({"cmd": "focus", "name": "sign-as"})
    app.key("Up")
    app.wait("acting as Bob", "return App.actAs === '' && d.find('key-trust').text === 'Trust';")
    need(app.js("return d.find('sign-as').displayText;") == (t.api("/api/identities")["identities"][0]["name"] or ""), "side bar")
    app.go("/identity", "return !!d.find('profile-save');")
    need(text_of(app, "profile-save") == "Save", "Save label")
    need(app.js(f"return d.findAll('identity').filter((x) => !!d.within(x, 'identity-signing')).map((x) => x.i.key).join() === {js_str(bob)};"),
         "signing badge back on Bob")
    return "identity page, Copy pasted back; as Night Choir (side bar followed): profile saved and erin trusted then untrusted, checked in the API; back to Bob from the side bar"
