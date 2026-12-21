"""Checks of backups in the app: Settings → Backup (saving a backup file, the automatic copies: their folder, on and
off, how many are kept, the last copy and the error of the last attempt), "Restore a backup…" into the running node
(the file, the words or the root key file, the three check boxes, then what came back), and the first-start step
that restores a backup right after the identity (a wrong file refused before anything is written; Skip).

Every node here is a throwaway: "bk" (its own node, following alice, carol and dave, a limit on carol, settings,
three library folders), then two more installs of bk's identity, made by the first-start setup: "bkskip" (the backup
step skipped, then a restore into it while it runs) and "bkfirst" (restored from bk's backup at first start). The
words and the backup files are never printed."""

import json
import re
import shutil
import time
from pathlib import Path

from checks_setup import Setup, failing, seg_pick, words_of
from driver import need
from helpers import js_str, own_node, szn

ORDER = 96
STEPS = ["backup_settings", "backup_first_start_skip", "backup_restore", "backup_first_start"]

ONE = [("light", (1440, 900)), ("dark", (1440, 900))]
COPY_NAME = re.compile(r"^sazanami-backup-\d{4}-\d{2}-\d{2}-\d{6}(-\d+)?\.szbackup$")
# Copies every this many seconds (the daemon's test knob).
EVERY = 2


# ---------------------------------------------------------------------------------------------------------------
# Helpers


def node_api(d):
    from apptest import Api
    a = json.loads((Path(d) / "api.json").read_text())
    return Api({"api": f"http://{a['addr']}", "token_file": str(Path(d) / "api.token")})


def section(app):
    app.js("d.closePopups(); Nav.settingsSection('backup'); return true;")
    app.wait("the Backup section", "const s = d.find('settings-tab'); return !!s && s.sections[s.section] === 'backup' "
             "&& !!d.find('backup-pane') && d.find('settings-tab').loaded;")
    app.idle()


def bk(t):
    """bk's node, its app (copies every EVERY seconds), and what it holds; made once."""
    b = t.__dict__.get("bk")
    if b:
        return b
    d = own_node(t, "bk")
    root = d / "root.key"
    app = t.open(d, "bk", env={"SZN_TEST_BACKUP_SECS": str(EVERY)})
    t.connected(app, 120)
    api = node_api(d)
    nodes = t.st["nodes"]
    order = [nodes[n]["key"] for n in ("alice", "carol", "dave")]
    for k in order:
        api("/api/follow", {"key": k})
    api("/api/limit", {"key": nodes["carol"]["key"], "limit": "double"})
    # A name: its profile comes back with the backup (the first start's name step is then left out).
    api("/api/profile", {"name": BK_NAME})
    libs = []
    for i, shared in ((1, True), (2, False), (3, False)):
        f = t.scratch / f"bk-lib-{i}"
        shutil.rmtree(f, ignore_errors=True)
        f.mkdir(parents=True)
        api("/api/library/add", {"path": str(f), "shared": shared, "scan": False})
        libs.append(f)
    device = next(x["key"] for x in api("/api/devices")["devices"] if x["this"])
    b = t.bk = {"dir": d, "root": root, "app": app, "api": api, "order": order, "libs": libs, "device": device,
                "key": api("/api/status")["identity"], "words": words_of(t, root)}
    return b


BK_NAME = "bk"


def bob_backup(t):
    """A backup file of another identity (bob's)."""
    f = t.scratch / "bob.szbackup"
    if not f.exists():
        szn(t, "backup", "save", f, data_dir=t.bob["data_dir"])
    return f


def damaged(t, good):
    """A copy of a backup file cut in half."""
    f = t.scratch / "bk-damaged.szbackup"
    data = good.read_bytes()
    f.write_bytes(data[:len(data) // 2])
    return f


def no_words_in(t, words, paths):
    """No sequence of three of the words in these files (root key files apart); how many were read."""
    needles = [" ".join(words[i:i + 3]).encode() for i in range(len(words) - 2)]
    seen = 0
    for r in paths:
        files = [r] if r.is_file() else [p for p in r.rglob("*") if p.is_file()]
        for f in files:
            if f.suffix == ".key":
                continue
            data = f.read_bytes()
            seen += 1
            for n in needles:
                need(n not in data, f"recovery words are in {f}")
    return seen


def facts(app, name="restore-facts"):
    """The facts shown, label → value."""
    v = app.js(f"const f = d.find({js_str(name)}); return f ? f.shown.map((r) => [r[0], String(r[1])]) : null;")
    need(v is not None, f"no {name}")
    return dict(v)


def restore_window(app):
    return "d.shell().settings.restore"


def open_restore(app, path):
    app.js(f"d.find('backup-pane').restoreFrom({js_str(str(path))}); return true;")
    app.wait("the restore window", "return !!d.find('restore-file') && !!d.find('restore-ok');", 10)
    app.idle()


def restore_result(app, timeout=120):
    """Waits for the restore window's answer: (error, report)."""
    w = restore_window(app)
    app.wait("the restore's answer", f"const w = {w}; return !w.busy && (w.error !== '' || !!w.report);", timeout)
    app.idle()
    return app.js(f"const w = {w}; return [w.error, w.report];")


# ---------------------------------------------------------------------------------------------------------------
# Settings → Backup: the automatic copies and saving a backup


def check_backup_settings(t):
    b = bk(t)
    app, api = b["app"], b["api"]
    section(app)
    st = api("/api/backup")
    need(not st["auto"] and st["dir"] is None and st["last"] is None, f"a fresh node's backup state {st}")
    need(app.js("return d.find('set-backup_dir').text;") == "", "a folder is shown")
    need(not app.js("return d.find('set-backup_auto').enabled;"), "the automatic copy can be turned on without a folder")
    need(app.js("return d.find('set-backup_keep').value;") == st["keep"], "the number of copies kept")
    need(not app.has(name="backup-last") and not app.has(name="backup-last-error"), "a last copy on a fresh node")
    texts = app.texts()
    for s in ("Save a backup…", "Restore a backup…", "Automatic copies", "Folder", "Copy every day and after changes",
              "Keep", "copies"):
        need(s in texts, f"{s!r} not shown")
    t.guard(app)
    t.shoot("settings-backup", app=app)

    # Saving: the default name in the folder chosen (the home folder without one), the file private.
    home = app.js("return Backend.defaultBackupFile('');")
    need(Path(home).parent == Path.home() and COPY_NAME.match(Path(home).name), f"the default file {home}")

    # The automatic copies: a folder with other files in it, on, the last 2 kept.
    copies = t.scratch / "bk-copies"
    shutil.rmtree(copies, ignore_errors=True)
    copies.mkdir(parents=True)
    other = {copies / "notes.txt": b"not a backup\n", copies / "sazanami-backup-2020-01-01-000000.szbackup": b"mine\n"}
    for f, data in other.items():
        f.write_bytes(data)
    app.fill("set-backup_dir", str(copies))
    app.key("Return")
    app.wait("the folder", "return d.find('set-backup_auto').enabled;", 15)
    need(api("/api/settings")["settings"]["backup_dir"] == str(copies), "the folder is not set")
    dflt = Path(app.js(f"return Backend.defaultBackupFile({js_str(str(copies))});"))
    need(dflt.parent == copies and COPY_NAME.match(dflt.name), f"the default file {dflt}")
    app.js("const b = d.find('set-backup_keep'); b.value = 2; b.valueModified(); return true;")
    app.idle()
    need(api("/api/settings")["settings"]["backup_keep"] == 2, "keep is not 2")
    t0 = time.time()
    app.click("set-backup_auto")
    app.wait("on", "return d.find('set-backup_auto').checked;", 10)
    need(api("/api/settings")["settings"]["backup_auto"] is True, "backup_auto is not on")
    made = set()
    end = time.time() + 40
    while time.time() < end and len(made) < 4:
        made |= {p.name for p in copies.iterdir() if COPY_NAME.match(p.name) and p not in other}
        time.sleep(0.2)
    need(len(made) >= 4, f"copies made in {time.time() - t0:.0f} s: {len(made)}")
    app.wait("the last copy shown", "const l = d.find('backup-last'); return !!l && l.text !== '';", 15)
    st = api("/api/backup")
    kept = sorted(p.name for p in copies.iterdir() if COPY_NAME.match(p.name) and p not in other)
    need(len(kept) == 2 and sorted(Path(c).name for c in st["copies"]) == kept, f"kept {kept}, node {st['copies']}")
    for f, data in other.items():
        need(f.read_bytes() == data, f"{f.name} changed")
    for f in kept:
        need((copies / f).stat().st_mode & 0o077 == 0, f"{f} can be read by others")
    last = app.js("return d.find('backup-last').text;")
    need(" · " in last and st["last"] and Path(st["last"]["path"]).name in kept, f"last copy {last!r}, node {st['last']}")
    t.guard(app)
    t.shoot("settings-backup-auto", app=app)

    # A folder that is not there: the error of the last attempt.
    gone = t.scratch / "bk-copies-gone"
    shutil.rmtree(gone, ignore_errors=True)
    app.fill("set-backup_dir", str(gone))
    app.key("Return")
    app.wait("the error", "const e = d.find('backup-last-error'); return !!e && e.text !== '';", 30)
    err = app.js("return d.find('backup-last-error').text;")
    st = api("/api/backup")
    need(str(gone) in err and err == st["error"], f"the error {err!r}")
    # The last copy stays the last one made.
    need(st["last"] and Path(st["last"]["path"]).parent == copies and Path(st["last"]["path"]).is_file(),
         f"the last copy after a failed one: {st['last']}")
    t.guard(app)
    t.shoot("settings-backup-error", app=app, views=ONE)

    # Off, into another folder (removed after the save: its setting is then left out of a restore).
    later = t.scratch / "bk-copies-later"
    shutil.rmtree(later, ignore_errors=True)
    later.mkdir(parents=True)
    app.click("set-backup_auto")
    app.wait("off", "return !d.find('set-backup_auto').checked;", 10)
    app.wait("no error with the copies off", "return !d.find('backup-last-error');", 10)
    # The folder emptied: the setting is gone (DATA-36), and the copies cannot be turned on.
    app.fill("set-backup_dir", "")
    app.key("Return")
    app.wait("no folder", "return d.find('settings-tab').value('backup_dir') === null;", 15)
    need(api("/api/settings")["settings"]["backup_dir"] is None, "the folder is still set")
    need(not app.js("return d.find('set-backup_auto').enabled;"), "the automatic copy can be turned on without a folder")
    app.fill("set-backup_dir", str(later))
    app.key("Return")
    app.wait("the folder", f"return d.find('settings-tab').value('backup_dir') === {js_str(str(later))};", 15)
    s = api("/api/settings")["settings"]
    need(not s["backup_auto"] and s["backup_dir"] == str(later), f"backup settings {s['backup_auto']} {s['backup_dir']}")

    # Settings to restore later: one used at once and one that waits for a restart.
    b["slots"] = s["upload_slots"] + 2
    b["announce"] = s["announce_per_hour"] + 5
    api("/api/settings", {"upload_slots": b["slots"], "announce_per_hour": b["announce"]})

    # Saving a backup: the file, private, its name shown.
    f = t.scratch / "bk.szbackup"
    if f.exists():
        f.unlink()
    app.js(f"d.find('backup-pane').saveTo({js_str(str(f))}); return true;")
    app.wait("saved", "const p = d.find('backup-pane'); return !!p.saved && !p.saving;", 60)
    need(f.exists() and (f.stat().st_mode & 0o077) == 0, "the backup file is not private")
    head = f.read_bytes().split(b"\n", 2)
    need(head[0] == b"sazanami backup v1" and head[1].decode() == b["key"], "the backup file's first lines")
    shown = facts(app, "backup-saved")
    need(shown.get("Saved", "").startswith(str(f) + " · "), f"saved {shown}")
    need(not app.has(name="backup-error"), "an error after the save")
    # Saved again over itself: written over.
    app.js(f"d.find('backup-pane').saveTo({js_str(str(f))}); return true;")
    app.wait("saved again", "const p = d.find('backup-pane'); return !!p.saved && !p.saving;", 60)
    need(not app.has(name="backup-error"), "saving over a backup file")
    t.guard(app)
    t.shoot("settings-backup-saved", app=app, views=ONE)
    # A folder that is not there: szn's error, the file saved before no longer shown.
    app.js(f"d.find('backup-pane').saveTo({js_str(str(gone / 'x.szbackup'))}); return true;")
    app.wait("the error", "const e = d.find('backup-error'); return !!e && e.text !== '';", 30)
    save_err = app.js("return d.find('backup-error').text;")
    need(not app.has(name="backup-saved"), "the file saved before is still shown")
    t.guard(app)
    t.shoot("settings-backup-save-error", app=app, views=ONE)
    b["file"] = f
    shutil.rmtree(later)
    # A folder that is gone by the restore.
    shutil.rmtree(b["libs"][2])
    return (f"Backup section (no folder: copy off); {len(made)} copies every {EVERY} s, the last 2 kept, 2 other files "
            f"untouched; the error of a missing folder ({err[:50]!r}); saved {f.name} (mode 600, "
            f"{f.stat().st_size} bytes, written over); a save into a missing folder refused ({save_err[:50]!r})")


# ---------------------------------------------------------------------------------------------------------------
# First start: a wrong file refused, then the step skipped


@failing
def check_backup_first_start_skip(t):
    b = bk(t)
    s = Setup(t, "bkskip")
    s.secrets.append(b["words"])
    app = s.app
    app.click("setup-have")
    app.wait("the words form", "return !!d.find('recovery-input');")
    need(app.js("return d.find('setup-make').text;") == "Continue", "the words form's button")
    app.fill("recovery-input", " ".join(b["words"]))
    app.click("setup-make")
    app.wait("the backup step", "return !!d.find('setup-backup-file') && !d.find('recovery-input');")
    need(app.js("return Backend.state;") == "no-node", "a node before the backup step")
    need(not app.js("return d.find('setup-backup-revoke').checked;"), "Revoke the old install is on")
    need(not app.js("return d.find('setup-backup-restore').enabled;"), "Restore is on without a file")
    need("Restores a backup made by Sazanami." in app.texts(), "the step's line")
    t.guard(app)
    s.shoot("setup-backup")
    # Back keeps the words; Continue again.
    app.click("setup-backup-back")
    app.wait("the words form", "return !!d.find('recovery-input');")
    need(app.js("return d.find('recovery-input').text;") == " ".join(b["words"]), "the words are gone after Back")
    app.click("setup-make")
    app.wait("the backup step", "return !!d.find('setup-backup-file');")

    root = s.home / "sazanami-root.key"
    refused = []
    for f, part in ((bob_backup(t), "this backup is for the identity"),
                    (damaged(t, b["file"]), "this backup file is damaged or incomplete"),
                    (t.scratch / "no-such.szbackup", "no such file")):
        app.fill("setup-backup-file", str(f))
        app.click("setup-backup-restore")
        app.wait("the error", "const e = d.find('setup-backup-error'); return !!e && e.text !== '';", 60)
        err = app.js("return d.find('setup-backup-error').text;")
        need(part in err, f"the error for {f.name}: {err!r}")
        need(app.js("return Backend.state;") == "no-node" and not root.exists() and not (s.dir / "identities").exists(),
             f"something was made with {f.name}")
        for w in b["words"]:
            need(w not in err.split(), "a word is in the error")
        refused.append(err)
        if len(refused) == 1:
            t.guard(app)
            s.shoot("setup-backup-error")
    app.click("setup-backup-skip")
    s.step("name", 90)
    need(s.api("/api/status")["identity"] == b["key"], "not bk's identity")
    need(not s.api("/api/follows")["following"], "follows without the backup")
    need(root.exists() and words_of(t, root) == b["words"], "the root key file written back")
    s.skip_to_library("name")
    t.guard(app)
    checked = s.check_secrets()
    s.close()
    return (f"words, then the backup step (its line, Revoke off, Back keeps the words); refused before anything was "
            f"written: another identity's ({refused[0][:40]!r}…), a damaged one ({refused[1][:44]!r}…), a missing "
            f"file; Skip made the node from the words alone; no word in {checked} files")


# ---------------------------------------------------------------------------------------------------------------
# Restore into the running node (bkskip, which follows erin first)


def check_backup_restore(t):
    b = bk(t)
    d = t.data / "setup-bkskip"
    need((d / "identities").exists(), "bkskip's node (made by the step before)")
    app = t.open(d, "bkskip")
    t.connected(app, 120)
    api = node_api(d)
    erin = t.st["nodes"]["erin"]["key"]
    api("/api/follow", {"key": erin})
    this = next(x["key"] for x in api("/api/devices")["devices"] if x["this"])
    before = [x["key"] for x in api("/api/follows")["following"]]
    need(before == [erin], f"follows before {before}")
    slots = api("/api/settings")["settings"]["upload_slots"]
    app.js("Nav.settingsSection('folders'); return true;")
    app.idle()
    section(app)
    open_restore(app, b["file"])
    w = restore_window(app)
    need(app.js("return d.find('restore-file').text;") == str(b["file"]), "the file")
    need(app.js(f"return {w}.title;") == "Restore a backup", "the title")
    boxes = ["restore-settings", "restore-folders", "restore-revoke"]
    need(app.js(f"return {json.dumps(boxes)}.map((n) => d.find(n).checked);") == [False] * 3, "a box is ticked")
    need(not app.js("return d.find('restore-ok').enabled;"), "Restore is on without words")
    texts = app.texts()
    for s in ("Backup file", "Recovery words", "Root key file", "Settings", "Library folders", "Revoke the old install"):
        need(s in texts, f"{s!r} not in the window")
    t.guard(app)
    t.shoot("restore", app=app, window="restore", views=ONE)

    # Another identity's backup: szn's error, nothing changed.
    app.fill("restore-file", str(bob_backup(t)))
    app.fill("restore-words", " ".join(b["words"]))
    for n in boxes:
        app.click(n)
    app.click("restore-ok")
    err, rep = restore_result(app)
    need("this backup is for the identity" in err and not rep, f"another identity's backup: {err!r}")
    need([x["key"] for x in api("/api/follows")["following"]] == before, "follows changed")
    need(api("/api/settings")["settings"]["upload_slots"] == slots, "settings changed")
    need(app.js("return d.find('restore-words').text;") != "", "the words were cleared by an error")
    # A damaged file, with the root key file (a shot without words in it).
    seg_pick(app, "restore-from", "file")
    app.wait("the file field", "return !!d.find('restore-root-file') && !d.find('restore-words');")
    app.fill("restore-root-file", str(b["root"]))
    app.fill("restore-file", str(damaged(t, b["file"])))
    app.click("restore-ok")
    err2, rep = restore_result(app)
    need("this backup file is damaged or incomplete" in err2 and not rep, f"a damaged backup: {err2!r}")
    need([x["key"] for x in api("/api/follows")["following"]] == before, "follows changed")
    t.guard(app)
    t.shoot("restore-error", app=app, window="restore", views=ONE)

    # bk's backup with the three boxes, from the words.
    seg_pick(app, "restore-from", "words")
    app.wait("the words field", "return !!d.find('restore-words') && !d.find('restore-root-file');")
    need(app.js(f"return {json.dumps(boxes)}.map((n) => d.find(n).checked);") == [True] * 3, "a box went off")
    app.fill("restore-words", " ".join(b["words"]))
    app.fill("restore-file", str(b["file"]))
    app.click("restore-ok")
    err, rep = restore_result(app)
    need(err == "" and rep, f"the restore: {err!r}")
    need(app.js(f"return {w}.title;") == "Backup restored", "the title after")
    need(not app.has(name="restore-words"), "the words field is shown")
    left = app.js(f"const a = d.all(d.root({w})).find((x) => x.objectName === 'restore-words'); return a ? a.text : null;")
    need(left == "", "the words are left in their field")
    order = [x["key"] for x in api("/api/follows")["following"]]
    need(order == [erin] + b["order"], f"follows after {order}")
    carol = next(x for x in api("/api/follows")["following"] if x["key"] == t.st["nodes"]["carol"]["key"])
    need(carol["quota"] and carol["quota"]["custom"], f"carol's limit {carol['quota']}")
    s = api("/api/settings")
    need(s["settings"]["upload_slots"] == b["slots"] and s["settings"]["announce_per_hour"] == b["announce"],
         "settings not restored")
    need("announce_per_hour" in s["pending"], "the restart setting is not pending")
    folders = {f["path"]: f["shared"] for f in api("/api/library")["folders"]}
    libs = b["libs"]
    need(folders.get(str(libs[0])) is True and folders.get(str(libs[1])) is False and str(libs[2]) not in folders,
         f"folders {folders}")
    devs = {x["key"]: x for x in api("/api/devices")["devices"]}
    need(devs.get(b["device"], {}).get("revoked") and not devs[this]["revoked"], "bk's device is not revoked")
    f = facts(app)
    need(f.get("Follows") == "3 added", f"Follows {f.get('Follows')!r}")
    need(f.get("Limits") == "1 set", f"Limits {f.get('Limits')!r}")
    # Each setting by its name on the Settings page.
    applied = f.get("Settings", "").split(", ")
    need("Upload slots" in applied and "Announces" in applied and not any("_" in x for x in applied), f"Settings {f}")
    not_set = f.get("Not set", "").split("\n")
    need("Folder of the automatic copies: not on this computer" in not_set, f"Not set {f.get('Not set')!r}")
    need(f.get("Takes effect after a restart", "").split(", ") == ["Announces"], f"restart {f}")
    back = f.get("Folders", "").split("\n")
    need(f"{libs[0]} (Everyone)" in back and str(libs[1]) in back, f"Folders {f.get('Folders')!r}")
    need(f.get("Not on this computer") == str(libs[2]), f"Not on this computer {f.get('Not on this computer')!r}")
    revoked = f.get("Revoked", "")
    need(revoked.endswith(" entries kept") or revoked.endswith(" entry kept"), f"Revoked {revoked!r}")
    t.guard(app)
    t.shoot("restore-done", app=app, window="restore", views=ONE)
    app.click("restore-close")
    app.wait("closed", f"return !{w}.visible;", 10)
    # What the app shows now: the follows in the node's order, the folders, the new settings.
    app.js("Nav.settingsSection('follow'); return true;")
    app.wait("the follows", f"const t = d.find('followed-table'); return !!t && t.count === {len(order)};", 20)
    shown = app.js("const t = d.find('followed-table'); const o = []; for (let i = 0; i < t.count; i++) o.push(t.rowAt(i).key); return o;")
    need(shown == order, "the followed table is not the node's order")
    app.js("Nav.settingsSection('folders'); return true;")
    app.wait("the folders", f"const t = d.find('folders-table'); return !!t && t.count === {len(folders)};", 20)
    app.js("Nav.settingsSection('node'); return true;")
    app.wait("the settings", f"return d.find('set-upload_slots').value === {b['slots']} && !!d.find('restart-announce_per_hour');", 20)
    t.guard(app)

    # Again, from the root key file, no box ticked: here already.
    section(app)
    open_restore(app, b["file"])
    seg_pick(app, "restore-from", "file")
    app.wait("the file field", "return !!d.find('restore-root-file') && !d.find('restore-words');")
    app.fill("restore-root-file", str(b["root"]))
    app.frame()
    need(not app.has(name="restore-passphrase"), "a passphrase for a plain root key file")
    app.click("restore-ok")
    err, rep = restore_result(app)
    need(err == "" and rep, f"the second restore: {err!r}")
    f2 = facts(app)
    need(f2.get("Follows") == "0 added of 3" and "Revoked" not in f2 and "Settings" not in f2, f"again {f2}")
    need([x["key"] for x in api("/api/follows")["following"]] == order, "follows changed the second time")
    app.click("restore-close")
    t.guard(app)
    checked = no_words_in(t, b["words"], [d, app.log_path, t.data / "config" / "bkskip"])
    t.close(app)
    return (f"window (boxes off); another identity's backup and a damaged one refused, nothing changed; bk's with the three "
            f"boxes: follows {len(before)} → {len(order)} (erin first, then bk's 3 in order), carol's limit, 2 settings "
            f"(1 after a restart), each by its name ({f.get('Settings')!r}; not set: {f.get('Not set')!r}), 2 folders "
            f"back and 1 not on this computer, bk's device revoked "
            f"({revoked}); the views reloaded; again from the root key file: nothing new; no word in {checked} files")


# ---------------------------------------------------------------------------------------------------------------
# First start with bk's backup, revoking the old install


@failing
def check_backup_first_start(t):
    b = bk(t)
    s = Setup(t, "bkfirst")
    s.secrets.append(b["words"])
    app = s.app
    app.click("setup-have")
    app.wait("the words form", "return !!d.find('recovery-input');")
    app.fill("recovery-input", " ".join(b["words"]))
    app.click("setup-make")
    app.wait("the backup step", "return !!d.find('setup-backup-file');")
    app.fill("setup-backup-file", str(b["file"]))
    app.click("setup-backup-revoke")
    need(app.js("return d.find('setup-backup-revoke').checked;"), "Revoke the old install is off")
    app.click("setup-backup-restore")
    app.wait("the restore", "const s = d.find('setup'); return !!s && s.step === 'restored' && s.up && !!d.find('restore-facts');", 120)
    app.idle()
    api = s.api
    need(api("/api/status")["identity"] == b["key"], "not bk's identity")
    order = [x["key"] for x in api("/api/follows")["following"]]
    need(order == b["order"], f"follows {order}")
    carol = next(x for x in api("/api/follows")["following"] if x["key"] == t.st["nodes"]["carol"]["key"])
    need(carol["quota"] and carol["quota"]["custom"], f"carol's limit {carol['quota']}")
    conf = api("/api/settings")
    need(conf["settings"]["upload_slots"] == b["slots"] and conf["settings"]["announce_per_hour"] == b["announce"],
         "settings")
    need(not conf["pending"], f"pending after a first start {conf['pending']}")
    folders = {f["path"]: f["shared"] for f in api("/api/library")["folders"]}
    libs = b["libs"]
    need(folders.get(str(libs[0])) is True and folders.get(str(libs[1])) is False and str(libs[2]) not in folders,
         f"folders {folders}")
    devs = {x["key"]: x for x in api("/api/devices")["devices"]}
    need(devs.get(b["device"], {}).get("revoked"), "bk's device is not revoked")
    f = facts(app)
    need(f.get("Follows") == "3 added" and f.get("Limits") == "1 set", f"facts {f}")
    need("Takes effect after a restart" not in f, "a restart at first start")
    need(f.get("Not on this computer") == str(libs[2]) and "Revoked" in f, f"facts {f}")
    need("Upload slots" in f.get("Settings", "").split(", "), f"Settings {f.get('Settings')!r}")
    need(app.js("return d.findAll('recovery-word').length;") == 0, "words shown")
    root = s.home / "sazanami-root.key"
    need(root.exists() and words_of(t, root) == b["words"], "the root key file written back")
    t.guard(app)
    s.shoot("setup-restored")
    # The name, the download folder and the follows came back: straight to the folder to pick again.
    app.click("setup-restored-done")
    app.wait("the folders to pick again", "const s = d.find('setup'); return !!s && s.step === 'music' && s.up "
             "&& !!d.find('setup-again-0');", 60)
    app.idle()
    need(app.js("const k = d.find('setup').skip; return [!!k.name, !!k.follow, !!k.music];") == [True, True, False],
         "the steps left out")
    need(not app.has(name="setup-music") and app.js("return d.findAll('setup-again-path-0').length;") == 1,
         "the music folder field beside the folders to pick again")
    need(app.js("return d.find('setup-again-path-0').text;") == str(libs[2]), "the folder to pick again")
    texts = app.texts()
    need("Folders to pick again" in texts and "Shared with Nobody" in texts, "the music step's texts")
    need(app.js("return d.find('setup-skip').text;") == "Skip", "Skip before a folder is picked")
    t.guard(app)
    s.shoot("setup-restored-again")
    here = t.scratch / "bk-lib-3-here"
    shutil.rmtree(here, ignore_errors=True)
    here.mkdir(parents=True)
    app.js(f"d.find('setup').pickAgain(0, {js_str(str(here))}); return true;")
    app.wait("picked", "return !!d.find('setup-next') && !d.find('setup-again-0');", 30)
    need(app.js("return d.find('setup-again-path-0').text;") == str(here), "the folder picked")
    folders = {f["path"]: f["shared"] for f in api("/api/library")["folders"]}
    need(folders.get(str(here)) is False and str(libs[0]) in folders and str(libs[1]) in folders,
         f"folders after the pick {folders}")
    need(app.js("return d.find('setup-next').text;") == "Continue", "Continue once a folder is picked")
    app.click("setup-next")
    s.landed()
    need(app.js("return App.identities.length;") == 1, "identities")
    need(api("/api/profile").get("name") == BK_NAME, "the name")
    t.guard(app)
    checked = s.check_secrets()
    shutil.rmtree(here, ignore_errors=True)
    s.close()
    return (f"words, bk's backup with Revoke: Backup restored ({', '.join(k for k in f)}); follows in bk's order, "
            f"carol's limit, settings named (no restart), 2 folders and 1 not on this computer, bk's device revoked; "
            f"Continue: no name or follow step, the music step lists the folder to pick again (not shared), picked, "
            f"Continue; then the library; no word in {checked} files")

