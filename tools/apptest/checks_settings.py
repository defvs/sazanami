"""Checks of the Settings tab: library folders (sharing, adding, rescanning, removing), following and trusts (follow
by link, order, limits, trust, block), identity (follow link, profile, devices and a revoke with the root key) and the
node's settings (changed at once, the restart note, the app's own). What the app shows is compared with what bob's
node answers."""

import json
import shutil
import struct
import time
import zlib
from pathlib import Path

from driver import Fail, need
from helpers import js_str, szn

ORDER = 40
STEPS = ["settings_folders", "settings_follow", "settings_identity", "settings_node"]


def section(app, name):
    """The Settings tab at a section."""
    app.js(f"d.closePopups(); Nav.settingsSection({js_str(name)}); return true;")
    app.wait(f"the {name} section", f"const s = d.find('settings-tab'); return !!s && s.sections[s.section] === {js_str(name)};")
    app.idle()


def to_end(app):
    """The Settings pane scrolled to its end."""
    app.js("const f = d.find('settings-scroll').contentItem; f.contentY = Math.max(0, f.contentHeight - f.height); return true;")


def rows(app, table, field):
    """A field of every row of a table, in the table's order."""
    return app.js(f"""const t = d.find({js_str(table)}); if (!t) return null;
        const out = []; for (let i = 0; i < t.count; i++) {{ const r = t.rowAt(i); out.push(r ? r[{js_str(field)}] : null); }}
        return out;""")


def pick(app, table, field, value):
    """Makes the row whose `field` is `value` the current one, as a click would."""
    ok = app.js(f"""const t = d.find({js_str(table)}); if (!t) return false;
        for (let i = 0; i < t.count; i++) {{ const r = t.rowAt(i); if (r && r[{js_str(field)}] === {json.dumps(value)}) {{ t.select(i); return true; }} }}
        return false;""")
    need(ok, f"no row with {field} {value} in {table}")
    app.idle()


def confirm(app, heading_part):
    """Answers the question shown (its heading holds `heading_part`) with its default button."""
    app.wait("the question", "return !!d.find('msgbox-ok');", 10)
    heading = app.js("return d.find('msgbox-heading').text;")
    need(heading_part in heading, f"the question is {heading!r}")
    app.click("msgbox-ok")
    app.wait("the question gone", "return !d.find('msgbox-ok');", 10)
    app.idle()
    return heading


def png(path, w=48, h=48, rgb=(40, 120, 200)):
    """A small PNG of one colour."""
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))

    def chunk(kind, data):
        c = kind + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c) & 0xFFFFFFFF)

    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
    return path


def check_settings_folders(t):
    """The folders as the node lists them (the download folder marked), sharing changed from its check box, a folder
    added through the prompt and removed after a question, a rescan."""
    app = t.app
    section(app, "folders")
    lib = t.api("/api/library")["folders"]
    conf = t.api("/api/settings")
    app.wait("the folders", f"const t = d.find('folders-table'); return !!t && t.count === {len(lib)};")
    shown = rows(app, "folders-table", "path")
    need(sorted(shown) == sorted(f["path"] for f in lib), f"folders shown {shown}, node {[f['path'] for f in lib]}")
    texts = app.texts()
    if any(f["path"] == conf["download_dir"] for f in lib):
        need(conf["download_dir"] + " (downloads)" in texts, "the download folder is not marked")
    t.shoot("settings-folders")

    # Sharing, from the check box of the folder that is not shared.
    inbox = next(f for f in lib if not f["shared"] and f["path"] != conf["download_dir"])
    at = f"return d.findAll('folder-shared').findIndex((x) => x.parent.row && x.parent.row.path === {js_str(inbox['path'])});"

    def flip():
        i = app.js(at)
        if i is None or i < 0:
            return False
        app.click("folder-shared", index=i)
        return True

    need(flip(), "no check box for the folder not shared")
    end = time.time() + 15
    while time.time() < end and not next(f for f in t.api("/api/library")["folders"] if f["path"] == inbox["path"])["shared"]:
        time.sleep(0.2)
    need(next(f for f in t.api("/api/library")["folders"] if f["path"] == inbox["path"])["shared"], "sharing did not change")
    app.idle()
    need(flip(), "no check box for the folder")
    end = time.time() + 15
    while time.time() < end and next(f for f in t.api("/api/library")["folders"] if f["path"] == inbox["path"])["shared"]:
        time.sleep(0.2)
    need(not next(f for f in t.api("/api/library")["folders"] if f["path"] == inbox["path"])["shared"], "sharing did not change back")

    # Adding a folder: the prompt, then the folder in the table; removing it after a question.
    extra = t.scratch / "extra-folder"
    shutil.rmtree(extra, ignore_errors=True)
    extra.mkdir(parents=True)
    app.click("folders-add")
    app.wait("the prompt", "return !!d.find('prompt-field');", 10)
    need(app.js("return d.find('prompt-heading').text;") == "Add a library folder", "the prompt's heading")
    t.shoot("prompt-folder", window="prompt", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.fill("prompt-field", str(extra / "missing"))
    app.click("prompt-ok")
    app.wait("the error", "const e = d.find('prompt-error'); return !!e && e.text !== '';", 15)
    error = app.js("return d.find('prompt-error').text;")
    t.shoot("prompt-error", window="prompt", views=[("light", (1440, 900))])
    app.fill("prompt-field", str(extra))
    app.click("prompt-ok")
    app.wait("the prompt closed", "return !d.find('prompt-field');", 20)
    app.wait("the new folder", f"const t = d.find('folders-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).path === {js_str(str(extra))}) return true; return false;", 20)
    need(any(f["path"] == str(extra) and f["shared"] for f in t.api("/api/library")["folders"]), "the folder is not added, shared")
    need(app.js("const s = d.find('folders-pane').sel; return !!s && s.path;") == str(extra), "the new folder is not selected")
    app.click("folders-rescan")
    app.idle()
    app.click("folders-remove")
    heading = confirm(app, str(extra))
    app.wait("the folder gone", f"const t = d.find('folders-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).path === {js_str(str(extra))}) return false; return true;", 20)
    need(not any(f["path"] == str(extra) for f in t.api("/api/library")["folders"]), "the folder is still in the library")
    shutil.rmtree(extra, ignore_errors=True)
    return f"{len(lib)} folders as the node lists them; sharing on and off; a missing folder refused ({error!r}); added, rescanned, removed after {heading!r}"


def follows(t):
    return t.api("/api/follows")


def check_settings_follow(t):
    """Follow by link (a bad one refused), the followed keys' order and limits, trust and block by key, Stop trusting
    and Unblock; alice and carol stay followed (the Downloads checks fetch from them)."""
    app = t.app
    section(app, "follow")
    nodes = t.st["nodes"]
    need(app.js("return d.find('follow-link').activeFocus;"), "the follow link field has no focus")
    app.fill("follow-link", "not a link")
    app.click("follow-follow")
    app.wait("the error", "const e = d.find('follow-error'); return !!e && e.text !== '';", 15)
    bad = app.js("return d.find('follow-error').text;")
    for who in ("alice", "carol"):
        if any(x["key"] == nodes[who]["key"] for x in follows(t)["following"]):
            continue
        app.fill("follow-link", nodes[who]["link"])
        app.click("follow-follow")
        app.wait(f"{who} followed", "return d.find('follow-link').text === '' && !d.find('follow-error');", 20)
    f = follows(t)
    keys = [x["key"] for x in f["following"]]
    need(nodes["alice"]["key"] in keys and nodes["carol"]["key"] in keys, f"not followed: {keys}")
    app.wait("the followed table", f"return d.find('followed-table').count === {len(keys)};", 15)
    need(rows(app, "followed-table", "key") == keys, "the followed table is not in the node's order")
    # A key just followed shows its fingerprint until the node has its profile.
    names_js = "const t = d.find('followed-table'); const out = []; for (let i = 0; i < t.count; i++) out.push(t.cell(t.rowAt(i), 'name').text); return out;"
    try:
        app.wait("Alice's name", names_js.replace("return out;", "return out.indexOf('Alice') >= 0;"), 60, 0.5)
    except Fail:
        pass
    names = app.js(names_js)
    need("Alice" in names, f"names {names}")
    # Order: the last one up.
    last = keys[-1]
    pick(app, "followed-table", "key", last)
    app.click("followed-up")
    app.wait("moved", f"const t = d.find('followed-table'); return t.count > 1 && t.rowAt({len(keys) - 2}).key === {js_str(last)};", 15)
    order = [x["key"] for x in follows(t)["following"]]
    need(order[len(keys) - 2] == last, f"the node's order {order}")
    need(app.js(f"const t = d.find('followed-table'); return t.rowAt(t.current).key === {js_str(last)};"), "the moved row is not current")
    app.click("followed-down")
    app.wait("moved back", f"return d.find('followed-table').rowAt({len(keys) - 1}).key === {js_str(last)};", 15)
    # Limits.
    pick(app, "followed-table", "key", nodes["alice"]["key"])
    app.click("followed-raise")
    app.wait("raised", "const t = d.find('followed-table'); return t.cell(t.rowAt(t.current), 'limit') === 'Raised';", 15)
    q = next(x for x in follows(t)["following"] if x["key"] == nodes["alice"]["key"])["quota"]
    need(q and q["custom"], f"the limit is not raised: {q}")
    t.shoot("settings-follow")
    # A followed key whose feed holders answer only through a relay (`reach` in the follows, after a sync round).
    need(app.js("const c = d.find('follow-pane').feedCell({ reach: 'relay_only' }); "
                "return c.icon === 'warning' && c.text === 'Blocked by NAT';"), "the relay-only feed cell")
    relay_only = ("const t = d.find('followed-table'); const rows = []; for (let i = 0; i < t.count; i++) "
                  "rows.push(Object.assign({}, t.rowAt(i))); rows[0].reach = 'relay_only'; "
                  "t.list.setJson(JSON.stringify(rows)); t.sync(); return true;")
    t.shoot("settings-follow-relay-only", views=[("light", (1440, 900)), ("dark", (800, 600))],
            prepare=lambda a: a.js(relay_only))
    app.js("d.find('follow-pane').load(); return true;")
    app.idle()
    app.click("followed-default")
    app.wait("default", "const t = d.find('followed-table'); return t.cell(t.rowAt(t.current), 'limit') === 'Default';", 15)
    # Trust and block by key; then undone.
    dave, mallory = nodes["dave"]["key"], t.st["mallory_key"]
    app.fill("follow-link", dave)
    app.click("follow-trust")
    app.wait("dave trusted", f"const t = d.find('trusted-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).key === {js_str(dave)}) return true; return false;", 20)
    by = app.js(f"const t = d.find('trusted-table'); for (let i = 0; i < t.count; i++) {{ const r = t.rowAt(i); if (r.key === {js_str(dave)}) return t.cell(r, 'by'); }} return null;")
    need(by and "You" in by, f"trusted by {by!r}")
    app.fill("follow-link", mallory)
    app.click("follow-block")
    app.wait("mallory blocked", f"const t = d.find('blocked-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).key === {js_str(mallory)}) return true; return false;", 20)
    f = follows(t)
    need(any(x["key"] == dave for x in f["own"]["trusts"]) and any(x["key"] == mallory for x in f["own"]["blocks"]),
         f"own trusts and blocks: {f['own']}")
    t.shoot("settings-follow-trusts", prepare=to_end)
    # Undone: carol (followed) trusts dave and blocks mallory too, so their rows stay, without "You".
    mine = "const t = d.find('{table}'); for (let i = 0; i < t.count; i++) {{ const r = t.rowAt(i); if (r.key === {key}) return t.cell(r, 'by').indexOf('You') < 0; }} return true;"
    pick(app, "trusted-table", "key", dave)
    app.click("trusted-untrust")
    app.wait("untrusted", mine.format(table="trusted-table", key=js_str(dave)), 20)
    pick(app, "blocked-table", "key", mallory)
    app.click("blocked-unblock")
    app.wait("unblocked", mine.format(table="blocked-table", key=js_str(mallory)), 20)
    f = follows(t)
    need(not f["own"]["trusts"] and not f["own"]["blocks"], f"left: {f['own']}")
    return f"a bad link refused ({bad!r}); followed {len(keys)} in the node's order, moved up and down, limit raised and back; dave trusted, mallory blocked, both undone"


def check_settings_identity(t):
    """The identities (Bob, Night Choir), the follow link and Copy, the profile saved and put back (a picture too),
    the devices, and a revoke with the root key file."""
    app = t.app
    section(app, "identity")
    ids = t.api("/api/identities")["identities"]
    app.wait("the identities", f"return d.find('identities-table').count === {len(ids)};", 15)
    need(rows(app, "identities-table", "key") == [i["key"] for i in ids], "the identities")
    link = t.api("/api/link")["link"]
    app.wait("the link", f"return d.find('identity-link').text === {js_str(link)};", 15)
    app.click("identity-copy")
    need(app.js("return Backend.clipboard();") == link, "Copy did not put the link on the clipboard")
    # A second device of bob's main identity, to revoke.
    bob_dir = Path(t.bob["data_dir"])
    other = t.data / "old-laptop"
    shutil.rmtree(other, ignore_errors=True)
    dev = szn(t, "init", "--root-key-out", other / "root.key", data_dir=other)["device"]
    szn(t, "device", "add", dev, "--root-key", bob_dir / "root.key", "--label", "Old laptop", "--yes", data_dir=bob_dir)
    shutil.rmtree(other, ignore_errors=True)
    app.js("d.find('identity-pane').load(); return true;")
    app.wait("the devices", "const t = d.find('devices-table'); for (let i = 0; i < t.count; i++) if (t.rowAt(i).label === 'Old laptop') return true; return false;", 20)
    devs = t.api("/api/devices")["devices"]
    need(rows(app, "devices-table", "key") == [x["key"] for x in devs], "the devices")
    t.shoot("settings-identity")

    # Profile: About changed and saved, then put back; a picture chosen, saved, then removed.
    before = t.api("/api/profile")
    about = before.get("about") or ""
    app.fill("profile-about", "Testing the profile.")
    app.wait("Save", "return d.find('profile-save').enabled && d.find('profile-save').highlighted;", 5)
    app.click("profile-save")
    app.wait("saved", "return !d.find('profile-save').enabled;", 15)
    need(t.api("/api/profile").get("about") == "Testing the profile.", "About was not saved")
    pic = png(t.scratch / "avatar.png")
    app.js(f"d.find('identity-pane').picture = {js_str(str(pic))}; return true;")
    app.idle()
    need(app.js("return d.find('profile-picture-file').text;") == "avatar.png", "the picture chosen is not named")
    app.click("profile-save")
    app.wait("saved", "return !d.find('profile-save').enabled;", 15)
    after = t.api("/api/profile")
    need(after.get("avatar"), f"no picture saved: {after}")
    app.wait("the picture", "const a = d.find('profile-picture'); return !!a && a.avatar !== '';", 15)
    t.shoot("settings-identity-profile", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("profile-remove")
    app.fill("profile-about", about)
    app.click("profile-save")
    app.wait("saved", "return !d.find('profile-save').enabled;", 15)
    back = t.api("/api/profile")
    need(not back.get("avatar") and (back.get("about") or "") == about, f"the profile is not back: {back}")

    # Revoke: a wrong file first, then bob's root key file.
    pick(app, "devices-table", "label", "Old laptop")
    app.click("device-revoke")
    app.wait("the revoke window", "return !!d.find('revoke-file');", 10)
    need(app.js("return d.find('revoke-heading').text;") == "Revoke Old laptop?", "the revoke window's title")
    app.fill("revoke-file", str(t.scratch / "no-such.key"))
    app.click("revoke-ok")
    app.wait("the error", "const e = d.find('revoke-error'); return !!e && e.text !== '';", 60)
    err = app.js("return d.find('revoke-error').text;")
    t.shoot("revoke", window="revoke", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    app.fill("revoke-file", str(bob_dir / "root.key"))
    need(not app.js("return d.find('revoke-passphrase') !== null;"), "a passphrase is asked for a file without one")
    app.click("revoke-ok")
    app.wait("revoked", "return !d.find('revoke-file');", 60)
    app.wait("the device revoked", "const t = d.find('devices-table'); for (let i = 0; i < t.count; i++) { const r = t.rowAt(i); if (r.label === 'Old laptop') return r.revoked; } return false;", 30)
    need(next(x for x in t.api("/api/devices")["devices"] if x["key"] == dev)["revoked"], "the node does not show the device revoked")
    # Night Choir: its link and profile.
    night = next(i for i in ids if not i["main"])
    pick(app, "identities-table", "key", night["key"])
    nlink = t.api(f"/api/link?as={night['key']}")["link"]
    app.wait("Night Choir's link", f"return d.find('identity-link').text === {js_str(nlink)};", 15)
    need(app.js("return d.find('profile-name').text;") == "Night Choir", "Night Choir's profile")
    return f"{len(ids)} identities, link copied, profile saved and put back (picture too), {len(devs)} devices; a wrong root key file refused ({err[:60]!r}); Old laptop revoked"


def check_settings_node(t):
    """Every setting shown with the node's value; a number, a check box and the name template changed at once; the
    restart note for a setting that waits for a restart, gone once put back; the app's own (keep sharing, colours)."""
    app = t.app
    section(app, "node")
    conf = t.api("/api/settings")
    s = conf["settings"]
    # Shown elsewhere: the name template (its own field), the folders' scanning (Library folders) and the automatic
    # backup copies (Backup). A phone's own (the Android app's network settings, docs/android/platform.md) do nothing
    # on a desktop.
    elsewhere = ("download_name", "watch", "rescan_minutes", "net_profile", "wifi_only", "metered_sync_interval_secs",
                 "backup_auto", "backup_dir", "backup_keep")
    keys = [k for k in s if k not in elsewhere]
    missing = app.js(f"return {json.dumps(keys)}.filter((k) => !d.find('set-' + k));")
    need(not missing or missing == ["p2p_port"] and s["p2p_port"] is None, f"settings not shown: {missing}")
    need(app.js("return d.find('template-field').text;") == (s["download_name"] or ""), "the name template")
    t.shoot("settings-node")
    t.shoot("settings-node-end", prepare=to_end)
    # A number: upload slots.
    slots = s["upload_slots"]
    app.js(f"const b = d.find('set-upload_slots'); b.value = {slots + 1}; b.valueModified(); return true;")
    app.idle()
    need(t.api("/api/settings")["settings"]["upload_slots"] == slots + 1, "upload slots not changed")
    app.js(f"const b = d.find('set-upload_slots'); b.value = {slots}; b.valueModified(); return true;")
    app.idle()
    # A restart setting: mDNS, the note, then back.
    mdns = s["mdns"]
    app.click("set-mdns")
    app.wait("the note", "return !!d.find('restart-mdns');", 15)
    need("mdns" in t.api("/api/settings")["pending"], "mdns not pending")
    t.shoot("settings-node-restart", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("set-mdns")
    app.wait("no note", "return !d.find('restart-mdns');", 15)
    need(t.api("/api/settings")["settings"]["mdns"] == mdns, "mdns not put back")
    # The name template: typed, then a placeholder put in.
    app.fill("template-field", "%artist%/%album%/")
    app.click("template-tracknum")
    app.wait("sent", "return App.inflight === 0;", 10)
    got = t.api("/api/settings")["settings"]["download_name"]
    need(got == "%artist%/%album%/%tracknum%", f"the template is {got!r}")
    app.fill("template-field", "nonsense %bogus%")
    app.key("Return")
    app.wait("the template's error", "const e = d.find('template-error'); return !!e && e.text !== '';", 10)
    msg = app.js("return d.find('template-error').text;")
    need(t.api("/api/settings")["settings"]["download_name"] == got, f"a bad template was taken ({msg!r})")
    t.shoot("settings-node-template-error", views=[("light", (1440, 900))])
    app.fill("template-field", "")
    app.key("Return")
    app.idle()
    need(t.api("/api/settings")["settings"]["download_name"] == "", "the template is not cleared")
    need(not app.js("return !!d.find('template-error');"), "the template's error stays")
    # The app's own.
    was = app.js("return App.keepSharing;")
    app.click("keep-sharing")
    need(app.js("return App.keepSharing;") != was, "keep sharing did not change")
    app.click("keep-sharing")
    need(app.js("return App.keepSharing;") == was, "keep sharing not put back")
    app.js("const c = d.find('colours'); c.picked('dark'); return true;")
    need(app.js("return Theme.choice;") == "dark", "colours")
    app.js("const c = d.find('colours'); c.picked('system'); return true;")
    return f"{len(keys)} settings shown; upload slots, mDNS (restart note shown and gone), name template (bad one refused: {msg[:60]!r}), keep sharing, colours"
