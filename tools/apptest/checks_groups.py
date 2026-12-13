"""Checks of private groups in the app. First what a node in no group shows of them: only File → New Group… and Join
Group… (no Groups section in Settings, the Shared check box in Library folders, no From in the filter pane, no "for"
in the review window). Then bob founds a group and invites alice; alice joins in an app of her own; her release
signed for the group shows in bob's library with the group's mark and passes the From filter; bob shares folders with
the group, signs a release for it; erin, whom no one follows, joins and signs one from the command line, and shows in
bob's Users and as its signer; bob downloads alice's release into the group's folder, and removes her; she forgets the
group. What the apps show is compared with what the nodes answer. Runs last: it changes the world."""

import json
import os
import re
import subprocess
import urllib.error
import urllib.parse
import urllib.request

import seed
from checks_downloads import wait_api, window
from checks_library import chip, grid, home, hover_tip, release_loaded
from checks_review import open_review, reopen, review, unticked, warning
from checks_settings import confirm, pick, rows, section
from driver import Fail, need
from helpers import js_str, szn

ORDER = 95
STEPS = ["groups_none", "groups_create", "groups_join", "groups_from", "groups_folders", "groups_sign",
         "groups_users", "groups_download", "groups_remove"]

GROUP = "Listening Club"
# alice's release for the group, and bob's.
ALICE_ALBUM = ("Velvet Static", "Private Pressing", ["Low Light", "Backroom", "Closing Time"])
BOB_ALBUM = ("Quiet Hours", "Night Tapes", ["Porch", "Streetlamp"])
ERIN_ALBUM = ("Paper Lanterns", "Small Hours Club", ["Lantern", "Ferry"])
# bob's release outside his library folders, reviewed and discarded.
LOOSE_ALBUM = ("Quiet Hours", "Loose Ends", ["Draft", "Demo"])

# What the steps hand on: the group's id, the invite link, alice's app, …
S = {}


def file_menu(app):
    """The File menu, open. (After other windows have come and gone, the menu bar can take a first click as closing
    the menu it still thinks open: a second one opens it.)"""
    for attempt in range(3):
        app.js("d.closePopups(); return true;")
        app.click("menu-file")
        try:
            app.wait("the File menu", "return !!d.find('menu-new-group');", 5)
            break
        except Fail:
            if attempt == 2:
                raise
    app.idle()


def file_item(app, item):
    """Picks an item of the File menu."""
    file_menu(app)
    app.click(item)


def groups_pane(app):
    section(app, "groups")
    app.wait("the groups", "const t = d.find('groups-table'); return !!t && t.count > 0;")
    app.idle()


def alice(t):
    return t.st["nodes"]["alice"]


def node_api(t, name, path, body=None):
    """A seeded node's API (as `szn` uses it)."""
    node = t.st["nodes"][name]
    req = urllib.request.Request(node["api"] + path, method="POST" if body is not None else "GET")
    req.add_header("Authorization", "Bearer " + open(node["token_file"]).read().strip())
    req.add_header("User-Agent", "sazanami-apptest")
    data = None
    if body is not None:
        req.add_header("Content-Type", "application/json")
        data = json.dumps(body).encode()
    try:
        with urllib.request.urlopen(req, data=data, timeout=60) as r:
            return json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        raise Fail(f"{name} {path}: {e.code} {e.read()[:300]!r}") from e


def alice_api(t, path, body=None):
    return node_api(t, "alice", path, body)


def group_of(api, gid):
    return api(f"/api/groups/{gid}")


def folder_row(t, path):
    return next((f for f in t.api("/api/library")["folders"] if f["path"] == str(path)), None)


def album(t, who, spec, seed_n):
    """A made-up digital release in a folder of its own under the scratch folder (made once)."""
    artist, title, tracks = spec
    d = t.scratch / "groups" / who / f"{artist} - {title}"
    if not d.exists():
        seed.synth_tracks(d, artist, title, tracks, seed_n, 4, "2024")
    return d


def alice_app(t):
    """alice's app (opened by groups_join)."""
    if not S.get("alice_app"):
        raise Fail("alice's app is not open (groups_join did not run)")
    return S["alice_app"]


def sync_both(t):
    gid = S["gid"]
    for api in (t.api, lambda p, b=None: alice_api(t, p, b)):
        try:
            api(f"/api/groups/{gid}/sync", {})
        except Fail:
            pass


# ---- The steps ----

def check_groups_none(t):
    """A node in no group: the File menu's two items, and nothing else of groups anywhere."""
    app = t.app
    if _has_route(t):
        need(t.api("/api/groups").get("groups", []) == [], "bob's node has a group already")
    need(not app.js("return App.hasGroups;"), "the app thinks bob's node has a group")
    file_menu(app)
    need(app.has(name="menu-join-group"), "no Join Group… in the File menu")
    t.shoot("menu-file-groups", prepare=file_menu, views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.js("d.closePopups(); return true;")
    # Settings: no Groups section; the folders' Shared check boxes.
    app.js("Nav.settingsSection('folders'); return true;")
    app.wait("the folders", "const t = d.find('folders-table'); return !!t && t.count > 0;")
    listed = app.js("return d.find('settings-tab').listed;")
    need("groups" not in listed, f"a Groups section without a group: {listed}")
    need(not app.has(name="settings-section-groups"), "a Groups item in the Settings list")
    need(app.has(name="folder-shared") and not app.has(name="folder-share"), "not the Shared check boxes")
    # The Library's filters: From has Public and the unsigned releases here only.
    home(app)
    need(app.js("const f = d.find('filter-from'); return !!f && d.shown(f);"), "no From group in the filter pane")
    flags = app.js("return d.all(d.find('filter-from')).map((x) => x.objectName).filter((n) => n.startsWith('filter-'))"
                   ".filter((n) => n !== 'filter-from');")
    need(flags == ["filter-public", "filter-unsigned"], f"From's boxes {flags}")
    need(not app.has(name="filter-local"), "Here, unsigned still under Show")
    need(app.js("return Nav.params().show === undefined;"), "a show filter sent")
    need(app.js("return d.shell().review.audiences.length;") == 1, "a group to sign for")
    return f"File menu: New Group…, Join Group…; Settings sections {listed}; Shared check boxes; From: Public, Here, unsigned"


def _has_route(t):
    """The node answers `/api/groups` (the node's group routes are in)."""
    try:
        t.api("/api/groups")
        return True
    except Fail:
        return False


def check_groups_create(t):
    """File → New Group…: the name, then the group in Settings and the prompt for its first invite; the link to copy;
    a second invite cancelled."""
    app = t.app
    app.js("Nav.home(); return true;")
    app.idle()
    file_item(app, "menu-new-group")
    app.wait("the prompt", "return !!d.find('prompt-field');", 10)
    need(app.js("return d.find('prompt-heading').text;") == "New group", "the prompt's heading")
    app.fill("prompt-field", GROUP)
    t.shoot("prompt-new-group", window="prompt", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("prompt-ok")
    app.wait("the invite prompt", "const h = d.find('prompt-heading'); return !!h && h.text.startsWith('Invite someone');", 30)
    gs = t.api("/api/groups")["groups"]
    need(len(gs) == 1 and gs[0]["name"] == GROUP and gs[0]["role"] == "founder", f"groups {gs}")
    g = gs[0]
    S["gid"] = gid = g["id"]
    need(g["folder"], f"no group folder: {g}")
    heading = app.js("return d.find('prompt-heading').text;")
    need(heading == f"Invite someone to {GROUP}", f"the invite prompt's heading {heading!r}")
    need(app.js("return d.find('settings-tab').sections[d.find('settings-tab').section];") == "groups", "not at Groups")
    app.fill("prompt-field", "Alice")
    app.click("prompt-ok")
    app.wait("the link", "const l = d.find('group-invite-link'); return !!l && l.text.startsWith('sazanami://');", 30)
    link = app.js("return d.find('group-invite-link').text;")
    inv = group_of(t.api, gid)["invites"]
    need(len(inv) == 1 and inv[0]["link"] == link and inv[0]["name"] == "Alice" and inv[0]["state"] == "open", f"invites {inv}")
    note = app.js("return d.find('group-invite-note').text;")
    need(note.startswith("For Alice; works once, until "), f"the note {note!r}")
    S["link"] = link
    S["alice_invite"] = inv[0]["id"]
    # A second invite, cancelled.
    app.click("group-invite")
    app.wait("the invite prompt", "return !!d.find('prompt-field');", 10)
    app.fill("prompt-field", "Spare")
    app.click("prompt-ok")
    app.wait("two invites", "const t = d.find('group-invites-table'); return !!t && t.count === 2;", 30)
    spare = next(x for x in group_of(t.api, gid)["invites"] if x["name"] == "Spare")
    pick(app, "group-invites-table", "id", spare["id"])
    app.click("group-invite-cancel")
    wait_api("the invite cancelled", lambda: next(x for x in group_of(t.api, gid)["invites"] if x["id"] == spare["id"])["state"] == "cancelled", 15)
    app.wait("cancelled shown", "const t = d.find('group-invites-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).state === 'cancelled') return true; return false;", 15)
    need(not app.js("const r = d.find('group-invite-row'); return !!r && d.shown(r);"), "a link for a cancelled invite")
    pick(app, "group-invites-table", "id", S["alice_invite"])
    app.wait("alice's link", f"return d.find('group-invite-link').text === {js_str(link)};", 10)
    listed = app.js("return d.find('settings-tab').listed;")
    need("groups" in listed, f"no Groups section: {listed}")
    t.shoot("groups-founder", prepare=lambda a: (groups_pane(a), pick(a, "group-invites-table", "id", S["alice_invite"])))
    return f"group {gid[:12]} {GROUP!r} with its folder; invite for Alice ({link[:24]}…); 'Spare' cancelled"


def check_groups_join(t):
    """alice opens an app on her node: File → Join Group… with the link; waiting for the founder, then in the group,
    the members as both see them; bob sees the invite used."""
    gid = S["gid"]
    app = t.open(alice(t)["data_dir"], "alice")
    S["alice_app"] = app
    t.connected(app, 60)
    need(not app.js("return App.hasGroups;"), "alice is in a group already")
    file_item(app, "menu-join-group")
    app.wait("the prompt", "return !!d.find('prompt-field');", 10)
    need(app.js("return d.find('prompt-heading').text;") == "Join a group", "the prompt's heading")
    app.fill("prompt-field", S["link"])
    app.click("prompt-ok")
    app.wait("the group", "const t = d.find('groups-table'); return !!t && t.count === 1;", 30)
    first = app.js("return App.groups[0].state;")
    if first == "joining":
        state = app.js("return d.findAll('groups-table').length ? d.find('groups-table').rowAt(0).state : '';")
        need(state == "joining", f"state {state}")
        t.shoot("groups-joining", app=app, views=[("light", (1440, 900))])
    # Joined: the members, both online.
    app.wait("joined", "return App.groups.length === 1 && App.groups[0].state === 'joined';", 120)
    app.wait("two members", "const t = d.find('group-members'); return !!t && t.count === 2;", 60)
    names = rows(app, "group-members", "name")
    need(sorted(names) == ["Alice", "Bob"], f"alice sees members {names}")
    need(not app.has(name="group-invite") and app.has(name="group-leave"), "a member's buttons")
    need(app.js("return d.find('group-leave').text;") == "Leave group", "Leave group")
    g = alice_api(t, f"/api/groups/{gid}")
    need(g["state"] == "joined" and g["role"] == "member" and g["folder"], f"alice's group {g}")
    # bob: alice online, the invite used by her.
    bob = t.app
    groups_pane(bob)
    bob.wait("alice in bob's members", "const t = d.find('group-members'); return !!t && t.count === 2;", 60)
    wait_api("alice online at bob's", lambda: any(m["name"] == "Alice" and m["online"] for m in group_of(t.api, gid)["members"]), 60, 1)
    bob.wait("online shown", "const t = d.find('group-members'); for (let i = 0; i < t.count; i++) { const m = t.rowAt(i); if (m.name === 'Alice' && m.online) return true; } return false;", 20)
    inv = next(x for x in group_of(t.api, gid)["invites"] if x["id"] == S["alice_invite"])
    need(inv["state"] == "used" and inv["used_by"] and inv["used_by"]["key"] == alice(t)["key"], f"invite {inv}")
    t.shoot("groups-member", app=app, prepare=groups_pane, views=[("light", (1440, 900)), ("dark", (800, 600))])
    t.shoot("groups-founder-joined", prepare=groups_pane, views=[("light", (1440, 900))])
    t.guard(app)
    return f"alice {'waited, then ' if first == 'joining' else ''}joined; members {sorted(names)}; Alice online at bob's; invite used"


def check_groups_from(t):
    """alice's release signed for the group, in a folder shared with it only: in bob's library with the group's mark
    (its hover text naming the group); the From group leaves out the public network or the group."""
    gid = S["gid"]
    app = t.app
    d = album(t, "alice", ALICE_ALBUM, 7101)
    a_dir = alice(t)["data_dir"]
    szn(t, "library", "add", d.parent, "--no-share", "--group", gid, data_dir=a_dir)
    imp = szn(t, "import", d, data_dir=a_dir, timeout=300)
    signed = szn(t, "import", "--sign", imp["id"], "--group", gid, data_dir=a_dir, timeout=300)
    S["alice_entry"] = signed["entry"]
    S["alice_version"] = signed["version"]
    title = ALICE_ALBUM[1]

    def at_bob():
        sync_both(t)
        x = t.api("/api/browse?kind=releases&limit=200&q=" + title.replace(" ", "+"))
        return next((r for r in x["items"] if r["title"] == title), None)
    row = wait_api("alice's group release at bob's", at_bob, 120, 2)
    need(row.get("groups") == [{"id": gid, "name": GROUP}], f"the row's groups {row.get('groups')}")
    S["alice_release"] = row["id"]
    # Never on the public network: carol follows alice and does not see it.
    node_api(t, "carol", "/api/sync", {})
    theirs = node_api(t, "carol", "/api/browse?kind=releases&limit=200&q=" + title.replace(" ", "+"))["items"]
    need(not any(r["title"] == title for r in theirs), "carol, in no group, has alice's group release")
    home(app)
    chip(app, "releases")
    app.wait("the group's release", f"return (d.findAll('release-tile') || []).some((x) => !!x.r && x.r.title === {js_str(title)});", 60)
    i = app.js(f"""const ms = d.findAll('mark'); for (let i = 0; i < ms.length; i++) {{
        const m = ms[i]; if (m.grouped && m.tip) return i; }} return -1;""")
    need(i >= 0, "no group mark in the grid")
    hover_tip(app, "mark", i)
    tip = app.js("return d.findAll('tip').map((x) => x.text);")
    need(tip == [f"{GROUP} · On the network"], f"the mark's hover text {tip}")
    t.shoot("library-group-mark", views=[("light", (1440, 900)), ("dark", (1440, 900))],
            prepare=lambda a: (home(a), chip(a, "releases"), hover_tip(a, "mark", i)))
    app.cmd({"cmd": "hover", "name": "chip-releases"})
    app.wait("gone", "return d.findAll('tip').length === 0;", 30)
    # From: the public network and the unsigned releases here left out: only the group's releases.
    need(app.js("const f = d.find('filter-from'); return !!f && d.shown(f);"), "no From group")
    app.click("filter-public")
    kept = f"net,local,shared,unshared,own,trusted,unsigned,group:{gid}"
    app.wait("public left out", f"return Nav.params().show === {js_str(kept)};")
    app.click("filter-unsigned")
    want = f"net,local,shared,unshared,own,trusted,group:{gid}"
    app.wait("unsigned left out", f"return Nav.params().show === {js_str(want)};")
    app.wait("the grid", "const g = d.find('results-grid'); return !!g && !d.find('results').loading;")
    app.idle()
    shown = grid(app, "release-tile", "r.title") or []
    need(shown and all(x == title for x in shown), f"with Public unticked: {shown}")
    t.shoot("filters-from", views=[("light", (1440, 900)), ("dark", (800, 600))], filters=True)
    # The group left out instead: alice's release gone.
    app.click("filter-public")
    app.click(f"filter-group-{gid}")
    app.wait("the group left out", "return Nav.params().show === 'net,local,shared,unshared,own,trusted,public';")
    app.wait("the grid", "const g = d.find('results-grid'); return !!g && !d.find('results').loading;")
    app.idle()
    shown2 = grid(app, "release-tile", "r.title") or []
    need(title not in shown2 and shown2, f"with the group unticked: {shown2[:5]}")
    # Both: nothing.
    app.click("filter-public")
    app.wait("nothing", "return Nav.params().show === 'none' && !!d.find('nothing-found');", 30)
    app.click("filter-reset")
    app.wait("reset", "return !Nav.filtered;")
    home(app)
    return f"alice's release at bob's with groups [{GROUP}]; hover {tip[0]!r}; Public unticked: {len(shown)} release(s), all the group's; group unticked: {len(shown2)}, not it"


def share_menu(app, path):
    """The Shared with menu of a library folder, open."""
    app.js("d.closePopups(); return true;")
    section(app, "folders")
    ok = app.js(f"""const t = d.find('folders-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).path === {js_str(str(path))}) {{ t.select(i); return true; }} return false;""")
    need(ok, f"{path} not in the folders")
    app.idle()
    ok = app.js(f"""const b = d.findAll('folder-share').find((x) => x.folder && x.folder.path === {js_str(str(path))});
        if (!b) return false; d.click(b); return true;""")
    need(ok, f"no Shared with button for {path}")
    app.wait("the menu", "return !!d.find('share-nobody');", 10)
    app.idle()


def share_text(app, path):
    return app.js(f"""const b = d.findAll('folder-share').find((x) => x.folder && x.folder.path === {js_str(str(path))});
        return b ? b.text : null;""")


def check_groups_folders(t):
    """Library folders with a group: "Shared with" in place of the Shared check box; a folder shared with the group,
    then with everyone too (after a question), then with nobody; adding a folder for the group alone."""
    gid = S["gid"]
    app = t.app
    section(app, "folders")
    need(app.has(name="folder-share") and not app.has(name="folder-shared"), "not the Shared with buttons")
    gfolder = t.api("/api/groups")["groups"][0]["folder"]
    need(share_text(app, gfolder) == GROUP, f"the group folder: {share_text(app, gfolder)!r}")
    inbox = next(f["path"] for f in t.api("/api/library")["folders"] if not f["shared"] and not f.get("groups"))
    need(share_text(app, inbox) == "Nobody", f"{inbox}: {share_text(app, inbox)!r}")
    # With the group.
    t.shoot("folders-share-menu", prepare=lambda a: share_menu(a, inbox), views=[("light", (1440, 900)), ("dark", (800, 600))])
    share_menu(app, inbox)
    app.click(f"share-group-{gid}")
    wait_api("shared with the group", lambda: folder_row(t, inbox).get("groups") == [gid] and not folder_row(t, inbox)["shared"], 15)
    app.wait("the text", f"return d.findAll('folder-share').some((x) => x.folder && x.folder.path === {js_str(inbox)} && x.text === {js_str(GROUP)});", 15)
    # With everyone too: a question first.
    share_menu(app, inbox)
    app.click("share-public")
    heading = confirm(app, "with everyone?")
    wait_api("shared with everyone too", lambda: folder_row(t, inbox)["shared"] and folder_row(t, inbox).get("groups") == [gid], 15)
    both = f"Everyone, {GROUP}"
    app.wait("the text", f"return d.findAll('folder-share').some((x) => x.folder && x.folder.path === {js_str(inbox)} && x.text === {js_str(both)});", 15)
    # With nobody.
    share_menu(app, inbox)
    app.click("share-nobody")
    wait_api("shared with nobody", lambda: not folder_row(t, inbox)["shared"] and not folder_row(t, inbox).get("groups"), 15)
    # Adding a folder: who to share it with.
    extra = t.scratch / "groups" / "extra-folder"
    extra.mkdir(parents=True, exist_ok=True)
    app.click("folders-add")
    app.wait("the prompt", "return !!d.find('prompt-share');", 10)
    need(not app.js("const c = d.find('prompt-check'); return !!c && d.shown(c);"), "the Share it check box with groups")
    app.fill("prompt-field", str(extra))
    app.js(f"d.find('prompt-share').value = {js_str(gid)}; return true;")
    t.shoot("prompt-folder-groups", window="prompt", views=[("light", (1440, 900))])
    app.click("prompt-ok")
    app.wait("the prompt closed", "return !d.find('prompt-field');", 20)
    wait_api("the folder for the group", lambda: (folder_row(t, extra) or {}).get("groups") == [gid] and not folder_row(t, extra)["shared"], 20)
    app.wait("the new folder", f"return {js_str(GROUP)} === (function () {{ const b = d.findAll('folder-share').find((x) => x.folder && x.folder.path === {js_str(str(extra))}); return b ? b.text : ''; }})();", 20)
    app.click("folders-remove")
    confirm(app, str(extra))
    return f"group folder: {GROUP!r}; {inbox}: the group, then {both!r} after {heading!r}, then Nobody; a folder added for the group alone"


def check_groups_sign(t):
    """bob's release in a folder shared with the group only: the review signs it for the group by default (no share
    offer or warning: the folder is shared with it); for everyone asks first; the release page says "for" the group,
    and once the folder is no longer shared with it, that its members cannot download it. A release outside the
    library folders: unticking the share box shows a warning of who cannot download it, for the group and for
    everyone."""
    gid = S["gid"]
    app = t.app
    d = album(t, "bob", BOB_ALBUM, 7202)
    t.api("/api/library/add", {"path": str(d.parent), "shared": False, "groups": [gid], "scan": False})
    iid = open_review(t, f"Nav.importPath({js_str(str(d))})")
    v = t.api(f"/api/import/{iid}")
    sw = v.get("shared_with") or {}
    need(not sw.get("public") and sw.get("groups") == [gid], f"shared_with {v.get('shared_with')}")
    app.wait("for the group", f"return d.shell().review.signFor === {js_str(gid)};", 15)
    need(app.js("const c = d.find('review-sign-for'); return !!c && d.shown(c);"), "no for")
    need(not app.js("const c = d.find('review-share'); return !!c && d.shown(c);"), "a share offer for a folder shared with the group")
    need(warning(app) == "", f"a warning for a folder shared with the group: {warning(app)!r}")
    t.shoot("review-for-group", window="review-window", views=[("light", (1440, 900)), ("dark", (800, 600))])
    # For everyone: a question.
    review(app, "r.signFor = ''; return true;")
    app.idle()
    offer = app.js("const c = d.find('review-share'); return c && d.shown(c) ? c.text : '';")
    need(warning(app) == "", f"a warning while the box shares the folder: {warning(app)!r}")
    app.click("review-sign")
    app.wait("the question", "return !!d.find('msgbox-ok');", 10)
    heading = app.js("return d.find('msgbox-heading').text;")
    need(heading.endswith(" for everyone?"), f"the question {heading!r}")
    t.shoot("review-everyone-question", window="msgbox", views=[("light", (1440, 900))])
    app.click("msgbox-cancel")
    app.wait("no question", "return !d.find('msgbox-ok');", 10)
    review(app, f"r.signFor = {js_str(gid)}; return true;")
    app.idle()
    app.click("review-sign")
    app.wait("signed and closed", "return !d.shell().review.visible;", 120)
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "signed", f"state {v['state']}")
    entry = v["entry"]
    ent = t.api(f"/api/entries/{entry}")
    grp = ent.get("group") if isinstance(ent, dict) else None
    need(grp and grp.get("id") == gid, f"the entry's group {grp}")
    need(not folder_row(t, d.parent)["shared"], "the folder went public")
    # The release page.
    rid = wait_api("the release", lambda: next((r["id"] for r in t.api("/api/browse?kind=releases&limit=200&q=Night+Tapes")["items"] if r["title"] == BOB_ALBUM[1]), None), 30)
    app.js(f"d.closePopups(); Nav.open('release', {js_str(rid)}); return true;")
    release_loaded(app)
    words = app.js("return d.find('release-group').text;")
    need(words == f" for {GROUP}", f"release-group {words!r}")
    path = app.js("return d.find('release-path').text;")
    need(path.endswith(f" · Shared with {GROUP}"), f"release-path {path!r}")
    t.shoot("release-for-group", prepare=lambda a: (a.js(f"Nav.open('release', {js_str(rid)}); return true;"), release_loaded(a)))
    # A note on it: signed for the group; retracted.
    app.click("release-tab-notes")
    app.wait("notes", "return !!d.find('note-add');")
    hint = app.js("return d.find('note-text').hint;")
    need(hint == f"Note for {GROUP}", f"the note's hint {hint!r}")
    text = "Pressed for the club"
    app.fill("note-text", text)
    app.click("note-add")
    app.wait("the note", f"return !!d.find('notes-table') && d.texts().some((x) => x.indexOf({js_str(text)}) >= 0);", 30)
    note = next((x for x in t.api(f"/api/release/{urllib.parse.quote(rid, safe='')}")["notes"] if x.get("text") == text), None)
    need(note and (note.get("group") or {}).get("id") == gid and note.get("retractable"), f"the note on the node: {note}")
    nent = t.api(f"/api/entries/{note['id']}")
    need((nent.get("group") or {}).get("id") == gid, f"the note entry's group {nent.get('group')}")
    i = app.js(f"const t = d.find('notes-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).text === {js_str(text)}) return i; return -1;")
    app.js(f"d.find('notes-table').current = {i}; return true;")
    app.click("note-retract")
    app.wait("the question", "return d.shell().msgBox.visible;")
    app.click("msgbox-ok")
    app.wait("retracted", f"return !d.texts().some((x) => x.indexOf({js_str(text)}) >= 0);", 30)

    need(app.js("const x = d.find('release-unshared'); return !!x && d.shown(x);") is False, "a warning on the page")
    # Its folder no longer shared with the group: the page says its members cannot download it. Shared again.
    t.api("/api/library/add", {"path": str(d.parent), "shared": False, "groups": [], "scan": False})
    not_with = f"Members of {GROUP} cannot download this release: its folder is not shared with the group."

    def page_not_shared(a):
        a.js(f"d.closePopups(); Nav.open('release', {js_str(rid)}); return true;")
        release_loaded(a, rid)
        a.js("d.find('release-page').load(true); return true;")
        a.wait("the page read again", "const x = d.find('release-unshared'); return !!x && d.shown(x) && "
               f"x.text === {js_str(not_with)} && d.find('release-path').text.endsWith(' · Not shared');", 30)
        a.idle()
    page_not_shared(app)
    t.shoot("release-not-shared-group", views=[("light", (1440, 900)), ("dark", (800, 600))], prepare=page_not_shared)
    t.api("/api/library/add", {"path": str(d.parent), "shared": False, "groups": [gid], "scan": False})
    app.js(f"d.closePopups(); Nav.open('release', {js_str(rid)}); return true;")
    release_loaded(app, rid)
    app.js("d.find('release-page').load(true); return true;")
    app.wait("shared again", "const x = d.find('release-unshared'); "
             f"return d.find('release-path').text.endsWith({js_str(' · Shared with ' + GROUP)}) && (!x || !d.shown(x));", 30)
    app.js("Nav.home(); return true;")

    # A release outside the library folders, for the group: the box adds its folder shared with the group; unticked,
    # a warning says the group's members cannot download it, gone once ticked; for everyone, that others cannot.
    # Discarded.
    loose = album(t, "bob-loose", LOOSE_ALBUM, 7206)
    lid = open_review(t, f"Nav.importPath({js_str(str(loose))})")

    def loose_for(a, who):
        reopen(a, lid, 0)
        a.wait("the review read again", "return !d.shell().review.fresh;", 30)
        review(a, f"r.signFor = {js_str(who)}; return true;")
        a.idle()
    loose_for(app, gid)
    box = app.js("const c = d.find('review-share'); return c && d.shown(c) ? [c.text, c.checked] : null;")
    need(box == [f"Add {loose} to the library and share it with {GROUP}", True], f"the share box {box}")
    need(warning(app) == "", f"a warning while the box shares the folder: {warning(app)!r}")
    unticked(app)
    members = f"Members of {GROUP} cannot download this release: its folder is not shared with the group."
    need(warning(app) == members, f"the warning {warning(app)!r}")
    t.shoot("review-unshared-group", window="review-window",
            views=[(th, sz) for sz in [(1440, 900), (800, 600)] for th in ["light", "dark"]],
            prepare=lambda a: (loose_for(a, gid), unticked(a)))
    loose_for(app, gid)
    unticked(app)
    app.click("review-share")
    app.wait("the warning gone", "const m = d.find('review-unshared'); return !m || !d.shown(m);", 10)
    loose_for(app, "")
    unticked(app)
    others = f"{loose} is not in a library folder: others cannot download this release."
    need(warning(app) == others, f"the warning for everyone {warning(app)!r}")
    app.click("review-discard")
    app.wait("the question", "return !!d.find('msgbox-ok');", 10)
    app.click("msgbox-ok")
    app.wait("discarded and closed", "return !d.shell().review.visible;", 30)
    app.js("Nav.home(); return true;")
    return (f"signed {entry[:12]} for {GROUP}; for everyone asked {heading!r} (offer {offer!r}); page {words.strip()!r}, "
            f"{path.split(' · ')[-1]!r}; a note for the group, retracted; unshared: page {not_with!r}, "
            f"review warned for the group and for everyone")


def szn_text(t, *args, data_dir, timeout=120):
    """`szn …` as a person reads it (no --json), with no terminal: what it prints."""
    cmd = [str(t.bin / "szn"), "--data-dir", str(data_dir)] + [str(a) for a in args]
    e = {k: v for k, v in os.environ.items() if k not in ("SZN_DATA_DIR", "SZN_CONFIG", "SZN_PASSPHRASE")}
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, env=e, stdin=subprocess.DEVNULL)
    need(r.returncode == 0, f"szn {args[0]}: {r.stderr.strip()[-300:]}")
    return r.stdout


def browse_users(t, show):
    """The keys of bob's Users with a `show` (as the app sends it; "" for none)."""
    q = "/api/browse?kind=users&limit=200" + (f"&show={urllib.parse.quote(show, safe='')}" if show else "")
    return sorted(u["key"] for u in t.api(q)["items"])


def table_marks(app, section):
    """The marks of the shown track rows inside the shown item named `section`: whether each is the group's."""
    return app.js(f"""const s = d.find({js_str(section)}); if (!s) return null;
        return d.all(s).filter((m) => m.objectName === 'mark' && m.tip && !m.onCover && d.shown(m)).map((m) => m.grouped);""")


def results_ready(app):
    app.wait("the results", "return !d.find('results').loading;", 30)
    app.idle()


def users_shown(app, section):
    """The shown user tiles inside `section`: key, subtitle, and whether the tile has the group mark."""
    return app.js(f"""const s = d.find({js_str(section)}); if (!s) return null;
        const all = d.all(s);
        return all.filter((x) => x.objectName === 'user-tile' && d.shown(x) && x.u).map((x) => ({{
            key: x.u.key, name: x.u.name,
            sub: (all.find((y) => y.objectName === 'tile-sub' && y.parent === x) || {{}}).text,
            mark: all.some((y) => y.objectName === 'user-mark' && y.parent === x && d.shown(y)) }}));""")


def check_groups_users(t):
    """erin, whom no one follows, joins and signs a release for the group from the command line (whose review says
    nothing of sharing: the folder is shared with the group). In bob's library: erin among his Users with the group's
    mark, and the From filter keeping users as it keeps releases; the group's tracks with its mark at home and under
    Tracks; her release page and user page naming her, `szn show` and `szn search` too. Then bob removes her: gone
    from his Users."""
    gid = S["gid"]
    app = t.app
    club = [{"id": gid, "name": GROUP}]
    erin = t.st["nodes"]["erin"]
    ek, e_dir = erin["key"], erin["data_dir"]
    bk, ak = t.bob["key"], alice(t)["key"]
    carol = t.st["nodes"]["carol"]["key"]
    inv = t.api(f"/api/groups/{gid}/invite", {"name": "Erin"})
    node_api(t, "erin", "/api/groups/join", {"link": inv["link"]})
    wait_api("erin joined", lambda: node_api(t, "erin", f"/api/groups/{gid}")["state"] == "joined", 120, 2)
    # Her release, in a folder shared with the group only, reviewed and signed with `szn import --group`.
    d = album(t, "erin", ERIN_ALBUM, 7303)
    szn(t, "library", "add", d.parent, "--no-share", "--group", gid, data_dir=e_dir)
    out = szn_text(t, "import", d, "--group", gid, data_dir=e_dir, timeout=300)
    m = re.search(r"szn import --sign (\d+) --group (\S+)", out)
    need(m and m.group(2) == gid, f"no sign hint with the group: {out[-300:]!r}")
    need("not shared" not in out and "cannot download" not in out, f"the review on sharing: {out[-300:]!r}")
    signed = szn(t, "import", "--sign", m.group(1), "--group", gid, data_dir=e_dir, timeout=300)
    entry = signed["entry"]
    title = ERIN_ALBUM[1]

    def at_bob():
        sync_both(t)
        try:
            node_api(t, "erin", f"/api/groups/{gid}/sync", {})
        except Fail:
            pass
        x = t.api("/api/browse?kind=releases&limit=200&q=" + title.replace(" ", "+"))
        return next((r for r in x["items"] if r["title"] == title), None)
    row = wait_api("erin's group release at bob's", at_bob, 120, 2)
    signer = row.get("signer") or {}
    need((signer.get("name"), signer.get("class"), signer.get("groups")) == ("Erin", "other", club), f"signer {signer}")

    # The nodes: the users bob lists by default; with Public only, those with something public at his node (erin
    # too: he holds her public release, Quiet Harbour); with the group only, its members.
    pub_only = "net,local,shared,unshared,own,trusted,public,unsigned"
    grp_only = f"net,local,shared,unshared,own,trusted,group:{gid}"
    every = browse_users(t, "")
    need(ek in every and carol in every, f"bob's users {every}")
    pub, grp = browse_users(t, pub_only), browse_users(t, grp_only)
    need(carol in pub and ek in pub and bk in pub, f"Public only {pub}")
    need(grp == sorted([bk, ak, ek]), f"the group only: {grp}")

    # The app: the Users chip, every source, then each alone.
    home(app)
    chip(app, "users")
    tiles = {u["key"]: u for u in users_shown(app, "results-grid")}
    need(sorted(tiles) == every, f"tiles {sorted(tiles)} != {every}")
    need(tiles[ek]["sub"] == f"Member of {GROUP}" and tiles[ek]["name"] == "Erin", f"erin's tile {tiles[ek]}")
    need(tiles[ak]["sub"] == "Followed", f"alice's tile {tiles[ak]}")
    marked = sorted(k for k, u in tiles.items() if u["mark"])
    need(marked == sorted([bk, ak, ek]), f"group marks on {marked}")
    i = app.js(f"return d.findAll('user-mark').findIndex((m) => m.parent.u && m.parent.u.key === {js_str(ek)});")
    hover_tip(app, "user-mark", i)
    tip = app.js("return d.findAll('tip').map((x) => x.text);")
    need(tip == [GROUP], f"the mark's hover text {tip}")
    t.shoot("users-group", views=[("light", (1440, 900)), ("dark", (800, 600))], filters=True,
            prepare=lambda a: (home(a), chip(a, "users")))
    app.cmd({"cmd": "hover", "name": "chip-users"})
    app.wait("gone", "return d.findAll('tip').length === 0;", 30)

    def from_only(a, public):
        """Leaves the group (public) or the public network (not public) out of From, then the Users chip."""
        home(a)
        for n in [f"filter-group-{gid}"] if public else ["filter-public", "filter-unsigned"]:
            a.click(n)
        a.wait("the filter", f"return Nav.params().show === {js_str(pub_only if public else grp_only)};")
        chip(a, "users")
        results_ready(a)
    for public, show, name in [(True, pub_only, "users-from-public"), (False, grp_only, "users-from-group")]:
        from_only(app, public)
        keys = sorted(u["key"] for u in users_shown(app, "results-grid"))
        need(keys == browse_users(t, show), f"{name}: tiles {keys}, node {browse_users(t, show)}")
        t.shoot(name, views=[("light", (1440, 900))], filters=True, prepare=lambda a, p=public: from_only(a, p))

    # Track rows: the group's mark, at home (the Tracks section) and under the Tracks chip, From the group only.
    def home_group_only(a):
        home(a)
        a.click("filter-public")
        a.click("filter-unsigned")
        a.wait("the filter", f"return Nav.params().show === {js_str(grp_only)};")
        results_ready(a)
    home_group_only(app)
    app.wait("tracks at home", "const s = d.find('tracks'); return !!s && d.shown(s);", 30)
    at_home = table_marks(app, "tracks")
    need(at_home and all(at_home), f"marks of the tracks at home: {at_home}")
    t.shoot("home-from-group", views=[("light", (1440, 900)), ("dark", (1440, 900))], filters=True,
            prepare=home_group_only)
    chip(app, "tracks")
    results_ready(app)
    rows_ = app.js("const t = d.find('tracks-table'); const o = []; for (let i = 0; i < t.count; i++) o.push(t.rowAt(i).groups); return o;")
    need(rows_ and all(g == club for g in rows_), f"the track rows' groups {rows_[:3]}")
    marks = table_marks(app, "tracks-table")
    need(marks and all(marks), f"the track rows' marks {marks}")
    hover_tip(app, "mark", app.js("return d.findAll('mark').findIndex((m) => m.tip && !m.onCover && m.grouped && d.shown(m));"))
    tip = app.js("return d.findAll('tip').map((x) => x.text);")
    need(len(tip) == 1 and tip[0].startswith(GROUP + " · "), f"a track's mark: {tip}")
    t.shoot("tracks-group-marks", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (home_group_only(a), chip(a, "tracks")))
    app.cmd({"cmd": "hover", "name": "chip-tracks"})
    app.click("filter-reset")
    app.wait("reset", "return !Nav.filtered;")

    # Her release page and user page name her.
    app.js(f"d.closePopups(); Nav.open('release', {js_str(row['id'])}); return true;")
    release_loaded(app)
    by = app.js("return d.find('release-signer').text;")
    need(by == "Erin", f"signed by {by!r}")
    t.shoot("release-by-member", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.js(f"Nav.open('release', {js_str(row['id'])}); return true;"), release_loaded(a)))

    def user_page(a):
        a.js(f"d.closePopups(); Nav.open('user', {js_str(ek)}); return true;")
        a.wait("her page", f"const p = d.find('user-page'); return !!p && !!p.u && p.u.key === {js_str(ek)};", 30)
        a.idle()
    user_page(app)
    need(app.js("const g = d.find('user-groups'); return !!g && d.shown(g);"), "no groups line on her page")
    need(f"Member of {GROUP}" in app.texts(), f"her page: {[x for x in app.texts() if 'Member' in x]}")
    need(app.js("return d.find('user-name').text;") == "Erin", "her page's name")
    t.shoot("user-page-member", views=[("light", (1440, 900)), ("dark", (800, 600))], prepare=user_page)
    t.guard(app)

    # The command line at bob's: the signer named, and the record for the group.
    b_dir = t.bob["data_dir"]
    shown = szn_text(t, "show", entry, data_dir=b_dir)
    need(f"Erin (member of {GROUP})" in shown and "unknown signer" not in shown, f"szn show: {shown!r}")
    need(f"\nfor {GROUP}\n" in shown and f"  for {GROUP}" in shown, f"szn show, for the group: {shown!r}")
    found = szn_text(t, "search", title, data_dir=b_dir)
    need(f"Erin (member of {GROUP})" in found, f"szn search: {found!r}")
    hit = next((h for h in szn(t, "search", title, data_dir=b_dir) if h["entry"] == entry), None)
    need(hit and hit["author"].get("name") == "Erin" and hit["author"].get("groups") == club, f"search JSON {hit}")

    # bob removes erin: no longer one of his users, her release gone.
    t.api(f"/api/groups/{gid}/remove", {"key": ek})
    wait_api("erin gone from bob's users", lambda: ek not in browse_users(t, ""), 30)
    home(app)
    chip(app, "users")
    app.wait("her tile gone", f"return !d.findAll('user-tile').some((x) => d.shown(x) && x.u && x.u.key === {js_str(ek)});", 30)
    home(app)
    line = next((ln for ln in shown.splitlines() if "Erin" in ln), "")
    return (f"erin's tile {tiles[ek]['sub']!r} with the mark; users: every {len(every)}, Public only "
            f"{len(pub)}, the group only {len(grp)}; tracks marked ({len(at_home)} at home, {len(marks)} "
            f"under Tracks); signer 'Erin'; szn show {line.strip()!r}; removed: gone")


def check_groups_download(t):
    """alice's group release: the download window shows the group's folder (not to be changed) and says it is shared
    with the group only; the node saves it there."""
    gid = S["gid"]
    app = t.app
    rid = S["alice_release"]
    gfolder = t.api("/api/groups")["groups"][0]["folder"]
    app.js(f"d.closePopups(); Nav.reset(); Nav.downloadRequested({js_str(rid)}, []); return true;")
    window(app)
    need(app.js("return d.find('download-to').text;") == gfolder, f"Save to {app.js('return d.find(\"download-to\").text;')!r}")
    need(not app.js("return d.find('download-to').enabled;"), "Save to can be changed")
    need(app.js("const r = d.find('download-group'); return !!r && d.shown(r);"), "no group note")
    t.shoot("download-group", window="download-window", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: (a.js(f"Nav.downloadRequested({js_str(rid)}, []); return true;"), window(a)))
    before = {j["id"] for j in t.api("/api/downloads")["downloads"]}
    app.js(f"Nav.downloadRequested({js_str(rid)}, []); return true;")
    window(app)
    app.click("download-ok")
    app.wait("the window closed", "return !d.find('download-tracks');", 30)
    job = wait_api("the job", lambda: next((j for j in t.api("/api/downloads")["downloads"] if j["id"] not in before), None), 30)
    need((job.get("group") or {}).get("id") == gid, f"the job's group {job.get('group')}")
    done = wait_api("the job done", lambda: (lambda j: j if j["state"] in ("done", "failed", "cancelled") else None)(
        next(j for j in t.api("/api/downloads")["downloads"] if j["id"] == job["id"])), 180, 1)
    need(done["state"] == "done", f"job {done['state']}: {done.get('error')}")
    out = done.get("output") or done.get("out_dir") or ""
    need(str(out).startswith(gfolder), f"saved to {out!r}, not under {gfolder}")
    # The Downloads tab: the job's facts say whom it is shared with.
    key = f"d:{done['id']}"
    app.js(f"d.closePopups(); Nav.jobShown({js_str(str(done['id']))}); return true;")
    app.wait("the job shown", f"return Nav.tab === 1 && d.find('downloads-tab').selKey === {js_str(key)};", 15)
    app.wait("its facts", "return d.findAll('fact-name').some((x) => x.row[0] === 'Shared with');", 15)
    fact = app.js("const x = d.findAll('fact-name').find((x) => x.row[0] === 'Shared with'); return x.row[1];")
    need(fact == f"{GROUP} only", f"Shared with {fact!r}")
    t.shoot("downloads-group-job", views=[("light", (1440, 900))])
    app.js("Nav.home(); return true;")
    return f"Save to {gfolder} (locked), the group note shown; the job ({str(done['id'])[:8]}) done under it"


def check_groups_remove(t):
    """bob removes alice (after a question): his members without her; her app says Removed and offers to forget the
    group, which takes her back to a node in no group."""
    gid = S["gid"]
    app = t.app
    groups_pane(app)
    app.wait("the members", "const t = d.find('group-members'); return !!t && t.count === 2;", 30)
    pick(app, "group-members", "key", alice(t)["key"])
    app.click("group-remove")
    heading = confirm(app, f"from {GROUP}?")
    wait_api("alice removed", lambda: next(m for m in group_of(t.api, gid)["members"] if m["key"] == alice(t)["key"])["state"] == "removed", 15)
    app.wait("one member", "const t = d.find('group-members'); return !!t && t.count === 1;", 20)
    a = alice_app(t)
    wait_api("alice told", lambda: (sync_both(t), alice_api(t, f"/api/groups/{gid}")["state"] == "removed")[1], 120, 2)
    a.wait("removed shown", "return App.groups.length === 1 && App.groups[0].state === 'removed';", 60)
    groups_pane(a)
    state = a.js("return d.find('groups-table').rowAt(0) ? d.find('groups-table').rowAt(0).state : '';")
    need(state == "removed", f"state {state}")
    need(a.js("return d.find('group-leave').text;") == "Forget group", "no Forget group")
    t.shoot("groups-removed", app=a, prepare=groups_pane, views=[("light", (1440, 900))])
    a.click("group-leave")
    confirm(a, f"Forget {GROUP}?")
    a.wait("no group", "return !App.hasGroups;", 30)
    a.wait("back at the folders", "const s = d.find('settings-tab'); return s.sections[s.section] === 'folders' && !s.listed.includes('groups');", 15)
    need(alice_api(t, "/api/groups")["groups"] == [], "alice still has the group")
    t.guard(a)
    t.close(a)
    S["alice_app"] = None
    return f"asked {heading!r}; bob's members: 1; alice saw Removed, forgot the group: no Groups section"
