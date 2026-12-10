"""Checks of the review window (Sign and Edit): a copied CD rip folder and a store ZIP opened as a drop opens them, the
header, findings (the personal ones folded into one line) and tabs, a field edit, dropping a file, tag edits with "Set
on all tracks", a file whose tags the node cannot write, a blocked import, Discard, Sign; then Edit of the signed
release and "Sign replacement"; Sign… on the page of a release in the library, which then shows Edit…. What the window
shows is compared with what bob's node answers (`/api/import/{id}`, its tags, the signed records), and the files on
disk are read back. Runs after the other modules: it signs releases and shares a folder."""

import hashlib
import math
import shutil
import subprocess
import zipfile
from pathlib import Path

import seed
from checks_library import first_tile, home, release_loaded
from driver import Fail, need
from helpers import js_str

ORDER = 90
STEPS = ["review_rip", "review_tags", "review_blocked", "review_zip", "review_sign", "review_edit", "review_kept",
         "review_from_page"]

# What the steps hand on: the rip's import, its signed record, …
S = {}

UNWRITABLE = "This FLAC file has more than one VORBIS_COMMENT block."
LABEL = "Borrowed Drive Records"
# What the rip gives away: its log's folder holds the ripper's user name, a tag an e-mail address.
USER = "bob"
EMAIL = "bob.rips@example.org"
TITLE_FIX = "Fixed Title"
DATE_ALL = "2001"
EVENT = "Spring Session"


def work(t):
    d = t.scratch / "review"
    # Signing writes the tag fixes into these releases, so every run starts from new copies.
    if not S.get("work"):
        shutil.rmtree(d, ignore_errors=True)
        S["work"] = True
    d.mkdir(parents=True, exist_ok=True)
    return d


def flac_blocks(b):
    """The metadata blocks of a FLAC file's bytes, and where its audio starts."""
    need(b[:4] == b"fLaC", "not a FLAC file")
    at, blocks = 4, []
    while True:
        h = b[at]
        n = int.from_bytes(b[at + 1:at + 4], "big")
        blocks.append((h & 0x7F, b[at + 4:at + 4 + n]))
        at += 4 + n
        if h & 0x80:
            return blocks, at


def two_comment_blocks(f):
    """Gives a FLAC file its VORBIS_COMMENT block twice: the node cannot write tags into it."""
    b = f.read_bytes()
    blocks, audio = flac_blocks(b)
    i = next(k for k, x in enumerate(blocks) if x[0] == 4)
    blocks.insert(i + 1, blocks[i])
    out = bytearray(b"fLaC")
    for k, (kind, data) in enumerate(blocks):
        out += bytes([(0x80 if k == len(blocks) - 1 else 0) | kind]) + len(data).to_bytes(3, "big") + data
    f.write_bytes(bytes(out) + b[audio:])


def broken_checksum(f):
    """Changes a byte of a FLAC file's MD5 of its audio (in STREAMINFO): the import is blocked."""
    b = bytearray(f.read_bytes())
    b[30] ^= 0xFF
    f.write_bytes(bytes(b))


def gone(t, path):
    """Whether bob's node refuses a GET of `path`."""
    try:
        t.api(path)
    except Fail:
        return True
    return False


def tag(f, name):
    r = subprocess.run(["metaflac", f"--show-tag={name}", str(f)], capture_output=True, text=True, check=True)
    return [ln.split("=", 1)[1] for ln in r.stdout.splitlines() if "=" in ln]


def sha(f):
    return hashlib.sha256(Path(f).read_bytes()).hexdigest()


def safe(n):
    """A syncsafe 32-bit size (7 bits a byte)."""
    return bytes([(n >> 21) & 0x7F, (n >> 14) & 0x7F, (n >> 7) & 0x7F, n & 0x7F])


def id3(frames):
    """An ID3v2.4 tag of frames [(id, data, format flags)]."""
    body = b"".join(fid.encode() + safe(len(data)) + bytes([0, flags]) + data for fid, data, flags in frames)
    return b"ID3\x04\0\0" + safe(len(body)) + body


def text_frame(fid, value):
    """A text frame in UTF-8."""
    return (fid, b"\x03" + value.encode(), 0)


def wav(path, tag):
    """Writes a second of a stereo sine as a 16-bit WAV file at 44.1 kHz with this ID3v2 tag (an `id3 ` chunk)."""
    pcm = bytearray()
    for i in range(44100):
        v = int(math.sin(i * 330 * math.tau / 44100) * 12000).to_bytes(2, "little", signed=True)
        pcm += v + v
    fmt = (1).to_bytes(2, "little") + (2).to_bytes(2, "little") + (44100).to_bytes(4, "little") \
        + (176400).to_bytes(4, "little") + (4).to_bytes(2, "little") + (16).to_bytes(2, "little")
    body = b"WAVE"
    for cid, data in ((b"fmt ", fmt), (b"data", bytes(pcm)), (b"id3 ", tag)):
        body += cid + len(data).to_bytes(4, "little") + data + (b"\0" if len(data) % 2 else b"")
    path.write_bytes(b"RIFF" + len(body).to_bytes(4, "little") + body)


# ---- The window ----

def review(app, body):
    """JS on the review window (`r`)."""
    return app.js(f"const r = d.shell().review; {body}")


def settle(app, timeout=60):
    app.wait("the review's changes sent", "const r = d.shell().review; return r.settled();", timeout)
    app.idle()


def open_review(t, how):
    """Opens a review as the app does (`how`: JS that imports or edits) and waits until the import is ready."""
    app = t.app
    before = review(app, "return r.importId;")
    app.js(f"{how}; return true;")
    app.wait("the review window", f"const r = d.shell().review; return r.visible && r.importId !== '' && r.importId !== {js_str(before)};", 30)
    iid = review(app, "return r.importId;")
    app.wait("the review ready", "const x = d.find('review'); return !!x && (x.ready || x.error !== '') && d.shell().review.tv !== null;", 180)
    err = app.js("return d.find('review').error;")
    need(err == "", f"review {iid}: {err}")
    app.idle()
    return iid


def reopen(app, iid, tab=0):
    """Opens the review of `iid` again (a screenshot closes every window first), sized as the mockup's (1060 × 760,
    or 780 × 580 beside an 800 × 600 main window), at a tab."""
    w, h = (1060, 760) if app.at[0] >= 1000 else (780, 580)
    review(app, f"if (!r.visible || r.importId !== {js_str(iid)}) r.openFor({js_str(iid)}); r.width = {w}; r.height = {h}; return true;")
    app.wait("the review ready", "const x = d.find('review'); return !!x && x.ready && d.shell().review.tv !== null;", 60)
    review(app, f"r.tabs.currentIndex = {tab}; return true;")
    app.idle()


def select_file(app, table, path):
    i = review(app, f"const t = r.{table}; const i = t.rows.indexOf({js_str(path)}); if (i >= 0) t.select(i); return i;")
    need(i >= 0, f"{path} not in the {table}")
    app.frame()
    return i


def tag_rows(app):
    """The tag rows shown for the selected file: [[name, value], …]."""
    return app.js("return d.findAll('review-tag').map((x) => [d.within(x, 'review-tag-name').text, d.within(x, 'review-tag-value').text]);")


def node_tags(t, iid, path):
    f = next((x for x in t.api(f"/api/import/{iid}/tags")["files"] if x["path"] == path), None)
    need(f is not None, f"no tags of {path}")
    return f


def value_of(f, name):
    return [x["value"] for x in f["tags"] if x["name"].upper() == name]


def warning(app):
    """The review window's warning that the release cannot be downloaded, as shown ("" when hidden)."""
    return app.js("const m = d.find('review-unshared'); return m && d.shown(m) ? m.text : '';")


def unticked(app):
    """The share box unticked, once the review is read again (which ticks it as it opens), and the warning shown."""
    app.wait("the review read again", "return !d.shell().review.fresh;", 30)
    if app.js("return d.find('review-share').checked;"):
        app.click("review-share")
    app.wait("the warning", "const m = d.find('review-unshared'); return !!m && d.shown(m);", 10)


def shoot(t, name, iid, tab, then=None, views=None):
    def prepare(a):
        reopen(a, iid, tab)
        if then:
            then(a)
            a.idle()
    t.shoot(name, prepare=prepare, window="review-window", views=views)
    reopen(t.app, iid, tab)
    if then:
        then(t.app)


# ---- The steps ----

def make_rip(t):
    """A copy of bob's CD rip outside his library folders, its second track holding two VORBIS_COMMENT blocks; its log
    ripped to a folder in his user folder, its last track's comment his e-mail address."""
    d = work(t) / "CD Rip"
    if not d.exists():
        seed.copy(t.st["paths"]["my_rip"], d)
        tracks = sorted(d.glob("*.flac"))
        two_comment_blocks(tracks[1])
        log = next(d.glob("*.log"))
        text = seed.read_log(log)
        need("C:\\Rips\\" in text, "no rip folder in the log")
        seed.write_log(log, text.replace("C:\\Rips\\", f"C:\\Users\\{USER}\\Music\\Rips\\"))
        subprocess.run(["metaflac", f"--set-tag=COMMENT=Ripped by {EMAIL}", str(tracks[-1])], check=True)
    return d


def personal_rows(v):
    """The rows of the review's "things to check": the node's highlights, the same text in the same file once."""
    out = []
    for f in v["findings"]:
        if f["severity"] == "highlight" and (f.get("file"), f["message"]) not in [(x.get("file"), x["message"]) for x in out]:
            out.append(f)
    return out


def finding_rows(app):
    """The finding rows shown, top to bottom: [message, file link]."""
    return app.js("return d.findAll('review-finding').sort((a, b) => a.y - b.y).map((x) => "
                  "[d.within(x, 'review-finding-text').text, (d.within(x, 'review-finding-file') || { text: '' }).text]);")


def show_personal(app, on):
    """Opens or folds the review's things to check."""
    if review(app, "return r.showPersonal;") != on:
        app.click("review-personal-toggle")
        app.frame()
    need(review(app, "return r.showPersonal;") == on, f"things to check {'shown' if on else 'folded'}")


def check_review_rip(t):
    """A dropped CD rip folder: header, findings, the Release tab and a field edit, the Files tab with View, Drop and a
    finding's link."""
    app = t.app
    rip = make_rip(t)
    iid = open_review(t, f"Nav.importPath({js_str(str(rip))})")
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "ready", f"state {v['state']}")
    S["rip"] = {"iid": iid, "path": str(rip), "tracks": [x["pcm_id"] for x in v["tracks"]]}

    # Header.
    title = app.js("return d.find('review-title').text;")
    need(title == v["release"]["title"], f"title {title!r}, node {v['release']['title']!r}")
    facts = app.js("return d.find('review-facts').text;")
    need(facts.startswith("CD · ") and f"{len(v['tracks'])} tracks" in facts and "FLAC 16/44.1" in facts, f"facts {facts!r}")
    need(app.js("return d.find('review-path').text;") == str(rip), "the path")
    need(review(app, "return r.title;") == title, "the window's title")
    # Findings, most serious first; the personal ones (the user name in the log, the e-mail address in a tag; not the
    # log's paths) folded into one line.
    order = {"blocking": 0, "warning": 1, "info": 3}
    listed = sorted([f for f in v["findings"] if f["severity"] != "highlight"], key=lambda f: order.get(f["severity"], 4))
    personal = personal_rows(v)
    log_name = next(f["path"] for f in v["files"] if f.get("role") == "log")
    kinds = sorted({(f["file"] == log_name, f["message"]) for f in personal})
    need(kinds == [(False, f"tag e-mail address: {EMAIL}"), (True, f"user name: {USER}")], f"personal findings {kinds}")
    need(not any(":\\" in f["message"] for f in v["findings"]), "a path among the findings")
    need(app.js("return d.find('review-personal-text').text;") == f"{len(personal)} things to check", "the folded line")
    need(not review(app, "return r.showPersonal;"), "things to check folded at first")
    row = lambda f: [f["message"], (f.get("file") or "") + (f":{f['span']['line']}" if f.get("span") else "")]
    shown = finding_rows(app)
    problems = [row(f) for f in listed if f["severity"] in ("blocking", "warning")]
    notes = [row(f) for f in listed if f["severity"] not in ("blocking", "warning")]
    need(shown == problems + notes and shown, f"rows {shown}, node {problems + notes}")
    show_personal(app, True)
    need(app.js("return d.find('review-personal-toggle').text;") == "Hide", "Hide")
    shown = finding_rows(app)
    need(shown == problems + [row(f) for f in personal] + notes, f"rows {shown}, node {problems}, {personal}, {notes}")
    show_personal(app, False)
    need(app.js("return d.find('review-personal-toggle').text;") == "Show", "Show")
    need(len(finding_rows(app)) == len(problems + notes), "folded again")
    # Signing: the folder is outside the library folders.
    share = app.js("const c = d.find('review-share'); return c ? [c.text, c.checked] : null;")
    need(share == [f"Add {rip} to the library and share it", True], f"share box {share}")
    need(app.has(name="review-discard"), "Discard for a folder outside the library")
    need(app.js("return d.find('review-sign').text;") == "Sign", "Sign")
    need(app.js("return d.find('review-sign-as').enabled;"), "Sign as enabled")

    # Release: a field.
    fields = app.js("return d.all().filter((x) => x.objectName.startsWith('review-field-') && d.shown(x)).map((x) => x.objectName.slice(13));")
    need(fields == ["title", "artist", "date", "label", "catalog", "event", "folder", "comment"], f"fields {fields}")
    app.fill("review-field-label", LABEL)
    app.key("Return")
    settle(app)
    got = t.api(f"/api/import/{iid}")["release"].get("label")
    need(got == LABEL, f"label on the node: {got!r}")
    shoot(t, "review-release", iid, 0)
    shoot(t, "review-personal", iid, 0, then=lambda a: show_personal(a, True))
    show_personal(app, False)

    # Files: every file of the release, View of the log, Drop and Keep.
    app.click("review-tab-files")
    paths = [f["path"] for f in v["files"] if f.get("path")]
    rows = review(app, "return r.filesTable.rows;")
    need(sorted(rows) == sorted(paths), f"files {rows}, node {paths}")
    log = next(f["path"] for f in v["files"] if f.get("role") == "log")
    select_file(app, "filesTable", log)
    need(app.js("return d.find('review-view').enabled;"), "View for the log")
    app.click("review-view")
    app.wait("the text window", "return d.shell().text.visible;", 10)
    # The log as the node read it from the file.
    app.wait("the log's text", "const v = d.find('text-view'); return !!v && v.text !== '';", 30)
    need(app.js("return d.find('text-view').text;") == "\n".join(v["texts"][log]), "the log is not the node's text")
    need(app.js("return d.find('text-path').text;") == log, "the text window's file")
    need(not app.js("const e = d.find('text-error'); return !!e && e.visible;"), "an error in the text window")
    app.js("d.shell().text.close(); return true;")
    track = next(f["path"] for f in v["files"] if f.get("role") == "audio")
    select_file(app, "filesTable", track)
    need(not app.js("return d.find('review-drop').enabled;"), "audio cannot be dropped")
    photo = "IMG_0042.jpg"
    select_file(app, "filesTable", photo)
    app.click("review-drop")
    settle(app)
    dropped = next(f for f in t.api(f"/api/import/{iid}")["files"] if f.get("path") == photo)["dropped"]
    need(dropped, f"{photo} dropped on the node")
    need(app.js("return d.find('review-drop').text;") == "Keep", "Keep")
    note = app.js(f"const t = d.shell().review.filesTable; const i = t.rows.indexOf({js_str(photo)}); return t.cell(t.rows[i], 'note').text;")
    need(note == "Dropped", f"note {note!r}")
    shoot(t, "review-files", iid, 1, then=lambda a: select_file(a, "filesTable", photo))
    # A finding's link shows its file.
    target = app.js("const l = d.findAll('review-finding-file').find((x) => x.active); return l ? l.text : '';")
    if target:
        app.js("d.click(d.findAll('review-finding-file').find((x) => x.active)); return true;")
        app.frame()
        at = review(app, "return [r.tabs.currentIndex, r.filesTable.rowAt(r.filesTable.current)];")
        need(at[0] == 1 and target.startswith(at[1]), f"the link {target} showed {at}")
    t.guard(app)
    return (f"review {iid} of {rip.name}: {len(v['tracks'])} tracks, {len(problems + notes)} findings and {len(personal)} things to check, label set, {len(paths)} files, "
            f"{photo} dropped" + (f", link {target}" if target else ""))


def check_review_tags(t):
    """The Tags tab: a TITLE fixed on one file, DATE set on all tracks, a tag added and removed, the fact on a file
    whose tags the node cannot write."""
    app = t.app
    if "rip" not in S:
        check_review_rip(t)
    iid = S["rip"]["iid"]
    reopen(app, iid, 2)
    tv = t.api(f"/api/import/{iid}/tags")
    files = [f["path"] for f in tv["files"]]
    rows = review(app, "return r.tagsTable.rows;")
    need(sorted(rows) == sorted(files), f"tag files {rows}, node {files}")
    need(tv["write_tag_fixes"] is True, "write_tag_fixes on")
    first, bad = sorted(files)[0], sorted(files)[1]
    S["rip"]["first"], S["rip"]["bad"] = first, bad

    # TITLE of the first file.
    select_file(app, "tagsTable", first)
    shown = tag_rows(app)
    want = [[x["name"], x["value"]] for x in node_tags(t, iid, first)["tags"]]
    need(shown == want, f"tags shown {shown}, node {want}")
    i = next(k for k, x in enumerate(shown) if x[0].upper() == "TITLE")
    app.fill("review-tag-value", TITLE_FIX, index=i)
    settle(app)
    got = value_of(node_tags(t, iid, first), "TITLE")
    need(got == [TITLE_FIX], f"TITLE on the node: {got}")
    flag = app.js(f"const t = d.shell().review.tagsTable; return t.cell({js_str(first)}, 'flag').icon || '';")
    if flag != "edit":
        seen = app.js(f"const r = d.shell().review; const f = r.tagMap[{js_str(first)}]; "
                      f"return [!!f, f ? f.edited : null, f ? f.writable : null, Object.keys(r.tagDirty), r.findings.filter((x) => x.file === {js_str(first)}).map((x) => x.severity)];")
        need(False, f"flag {flag!r}; window: in tags, edited, writable, dirty, findings {seen}; node edited {node_tags(t, iid, first)['edited']}")

    # DATE on every file (added to the first one when it has none).
    shown = tag_rows(app)
    i = next((k for k, x in enumerate(shown) if x[0].upper() == "DATE"), None)
    if i is None:
        i = len(shown)
        app.click("review-tag-add")
        app.wait("a new tag row", f"return d.findAll('review-tag').length === {i + 1};", 10)
        app.fill("review-tag-name", "DATE", index=i)
    app.fill("review-tag-value", DATE_ALL, index=i)
    need(app.js("return d.find('review-tag-all').enabled;"), "Set on all tracks enabled")
    app.click("review-tag-all")
    settle(app)
    tv = t.api(f"/api/import/{iid}/tags")
    dates = {f["path"]: value_of(f, "DATE") for f in tv["files"]}
    need(all(d == [DATE_ALL] for d in dates.values()), f"DATE on the node: {dates}")
    select_file(app, "tagsTable", sorted(files)[-1])
    shown = dict(tag_rows(app))
    need(shown.get("DATE") == DATE_ALL, f"DATE shown on the last file: {shown}")

    # A tag added, then removed.
    select_file(app, "tagsTable", first)
    n = len(tag_rows(app))
    app.click("review-tag-add")
    app.wait("a new tag row", f"return d.findAll('review-tag').length === {n + 1};", 10)
    app.fill("review-tag-name", "mood", index=n)
    app.fill("review-tag-value", "Calm", index=n)
    settle(app)
    need(value_of(node_tags(t, iid, first), "MOOD") == ["Calm"], "MOOD added on the node")
    app.js(f"d.click(d.findAll('review-tag-remove')[{n}]); return true;")
    settle(app)
    need(value_of(node_tags(t, iid, first), "MOOD") == [], "MOOD removed on the node")

    # The file the node cannot write.
    f = node_tags(t, iid, bad)
    need(f["writable"] is False and f["why"] == UNWRITABLE, f"{bad}: writable {f['writable']}, why {f['why']!r}")
    select_file(app, "tagsTable", bad)
    why = app.js("const x = d.find('review-unwritable-why'); return x ? x.text : null;")
    need(why == UNWRITABLE, f"shown {why!r}")
    flag = app.js(f"const t = d.shell().review.tagsTable; return t.cell({js_str(bad)}, 'flag').icon || '';")
    need(flag == "warning", f"{bad}: flag {flag!r} after its DATE edit")
    select_file(app, "tagsTable", first)
    need(not app.has(name="review-unwritable"), "no fact on a file the node can write")
    t.guard(app)
    shoot(t, "review-tags", iid, 2, then=lambda a: select_file(a, "tagsTable", first))
    shoot(t, "review-tags-unwritable", iid, 2, then=lambda a: select_file(a, "tagsTable", bad),
          views=[("light", (1440, 900)), ("dark", (800, 600))])
    return f"{len(files)} files; TITLE fixed on {first}; DATE {DATE_ALL} on all; MOOD added and removed; {bad}: {why}"


def check_review_blocked(t):
    """An import with a blocking finding: Sign is off; Discard asks, then the node forgets the import."""
    app = t.app
    d = work(t) / "Broken Download"
    if not d.exists():
        tracks = seed.synth_tracks(d, "Quiet Engines", "Broken Download", ["Static Field", "Night Bus"], 95, 3, "2024")
        broken_checksum(tracks[1])
    iid = open_review(t, f"Nav.importPath({js_str(str(d))})")
    v = t.api(f"/api/import/{iid}")
    need(v["blocked"], "blocked on the node")
    need(any(f["severity"] == "blocking" for f in v["findings"]), "a blocking finding")
    need(not app.js("return d.find('review-sign').enabled;"), "Sign off while blocked")
    shoot(t, "review-blocked", iid, 1, then=lambda a: select_file(a, "filesTable", sorted(x["path"] for x in v["files"] if x.get("path"))[1]))
    app.click("review-discard")
    app.wait("the question", "return d.shell().msgBox.visible;", 10)
    heading = app.js("return d.find('msgbox-heading').text;")
    need(heading == f"Discard {d.name}?", f"heading {heading!r}")
    need(app.js("return d.find('msgbox-ok').text;") == "Discard", "the button")
    app.click("msgbox-ok")
    app.wait("the window closed", "return !d.shell().review.visible;", 20)
    need(gone(t, f"/api/import/{iid}"), f"import {iid} still on the node")
    return f"review {iid}: blocked ({sum(f['severity'] == 'blocking' for f in v['findings'])} blocking), Sign off; discarded"


def make_zip(t):
    """A store download: a ZIP of tagged FLAC files (with the store's comment, which makes it digital) and a cover,
    alone in its folder."""
    z = work(t) / "store" / "Lumen Field - Glass Season.zip"
    if not z.exists():
        src = work(t) / "zipsrc"
        tracks = seed.synth_tracks(src, "Lumen Field", "Glass Season", ["Thaw", "Glass Season", "Low Sun"], 93, 4, "2025")
        for f in tracks:
            subprocess.run(["metaflac", "--set-tag=COMMENT=Visit https://lumenfield.bandcamp.com", str(f)], check=True)
        seed.save_jpeg(seed.abstract_image(600, 600, 94), src / "cover.jpg")
        z.parent.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(z, "w") as f:
            for p in tracks + [src / "cover.jpg"]:
                f.write(p, p.name)
    return z


def check_review_zip(t):
    """A dropped store ZIP: digital, the Store field, a TITLE fixed, signed as the second identity without sharing;
    the ZIP's file carries the fix and the record is no longer as downloaded."""
    app = t.app
    z = make_zip(t)
    iid = open_review(t, f"Nav.importPath({js_str(str(z))})")
    v = t.api(f"/api/import/{iid}")
    need(v["release"]["kind"] == "digital", f"kind {v['release']['kind']}")
    facts = app.js("return d.find('review-facts').text;")
    need(facts.startswith("Digital · 3 tracks"), f"facts {facts!r}")
    store = app.js("const f = d.find('review-field-store'); return f ? f.text : null;")
    need(store == v["release"]["digital"]["store"], f"Store field {store!r}, node {v['release']['digital']}")
    # The store's URL in the tags is not personal: nothing to check.
    need(not any(f["severity"] == "highlight" for f in v["findings"]), f"findings {v['findings']}")
    need(not app.has(name="review-personal"), "a line of things to check")
    need(len(finding_rows(app)) == len(v["findings"]), f"rows {finding_rows(app)}, node {v['findings']}")
    share = app.js("const c = d.find('review-share'); return c ? [c.text, c.checked] : null;")
    need(share == [f"Add {z.parent} to the library and share it", True], f"share box {share}")
    app.fill("review-field-store", "Example Store")
    app.key("Return")
    settle(app)
    need((t.api(f"/api/import/{iid}")["release"].get("digital") or {}).get("store") == "Example Store", "store on the node")
    shoot(t, "review-zip", iid, 0)
    # A TITLE fixed on the second file.
    reopen(app, iid, 2)
    second = sorted(review(app, "return r.tagsTable.rows;"))[1]
    select_file(app, "tagsTable", second)
    i = next(k for k, x in enumerate(tag_rows(app)) if x[0].upper() == "TITLE")
    app.fill("review-tag-value", "Glass Season (Edit)", index=i)
    settle(app)
    # Sign as the second identity, not sharing.
    ids = app.js("return App.identities.map((i) => [i.key, i.name || '']);")
    need(len(ids) >= 2, f"identities {ids}")
    other = ids[1]
    app.click("review-sign-as")
    app.wait("the list", "return d.find('review-sign-as').popup.opened;", 10)
    app.key("Down")
    app.key("Return")
    app.wait("the list closed", "return !d.find('review-sign-as').popup.visible;", 10)
    shown = app.js("return d.find('review-sign-as').displayText;")
    need(shown == other[1], f"Sign as shows {shown!r}")
    need(review(app, "return r.signAs;") == other[0], "Sign as picked")
    # Not sharing: a warning above the box says others cannot download it, until the box is ticked again.
    need(warning(app) == "", f"a warning while the box shares the folder: {warning(app)!r}")
    app.click("review-share")
    need(not app.js("return d.find('review-share').checked;"), "share box off")
    words = f"{z.parent} is not in a library folder: others cannot download this release."
    need(warning(app) == words, f"the warning {warning(app)!r}")
    shoot(t, "review-unshared", iid, 0, then=unticked,
          views=[(th, sz) for sz in [(1440, 900), (800, 600)] for th in ["light", "dark"]])
    app.click("review-share")
    app.wait("the warning gone", "const m = d.find('review-unshared'); return !m || !d.shown(m);", 10)
    app.click("review-share")
    need(warning(app) == words, f"the warning again {warning(app)!r}")
    app.click("review-sign")
    app.wait("signed and closed", "return !d.shell().review.visible;", 120)
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "signed", f"state {v['state']}")
    entry = v["entry"]
    rec = t.api(f"/api/show/{entry}")["records"][entry]
    need(rec["author"]["key"] == other[0], f"author {rec['author']}")
    need(rec["digital"]["as_downloaded"] is False, "no longer as downloaded")
    titles = [x.get("title") for x in rec["discs"][0]["tracks"]]
    need("Glass Season (Edit)" in titles, f"record titles {titles}")
    # The ZIP was rewritten with the fix.
    with zipfile.ZipFile(z) as f:
        member = next(n for n in sorted(f.namelist()) if n.endswith(".flac") and n == second.split("/")[-1])
        out = work(t) / "zip-check.flac"
        out.write_bytes(f.read(member))
    need(tag(out, "TITLE") == ["Glass Season (Edit)"], f"TITLE in the ZIP: {tag(out, 'TITLE')}")
    msg = app.js("return App.message;")
    need(msg == "Signed Glass Season.", f"status {msg!r}")
    t.guard(app)
    return f"review {iid}: digital, store set, TITLE fixed in the ZIP, signed {entry[:12]} as {other[1]}, not shared (the warning shown)"


def check_review_sign(t):
    """Signing the rip: shared as asked, the files on disk carry the fixed tags (not the one the node cannot write),
    their audio is unchanged, the record carries the fixes and leaves the dropped file out."""
    app = t.app
    if "first" not in S.get("rip", {}):
        check_review_tags(t)
    rip = S["rip"]
    iid, folder = rip["iid"], Path(rip["path"])
    bad = folder / rip["bad"]
    bad_before = sha(bad)
    reopen(app, iid, 0)
    need(app.js("return d.find('review-share').checked;"), "share box on")
    app.click("review-sign")
    app.wait("signed and closed", "return !d.shell().review.visible;", 120)
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "signed", f"state {v['state']}")
    entry = v["entry"]
    rip["entry"] = entry
    msg = app.js("return App.message;")
    need(msg.startswith("Signed ") and msg.endswith("."), f"status {msg!r}")
    # Files on disk.
    first = folder / rip["first"]
    need(tag(first, "TITLE") == [TITLE_FIX], f"TITLE on disk: {tag(first, 'TITLE')}")
    written = [f for f in sorted(folder.glob("*.flac")) if f != bad]
    need(all(tag(f, "DATE") == [DATE_ALL] for f in written), "DATE on disk")
    need(sha(bad) == bad_before, f"{bad.name} changed")
    need(not list(folder.glob(".*.szn-tmp")), "temporary files left")
    # The record.
    rec = t.api(f"/api/show/{entry}")["records"][entry]
    need(rec["label"] == LABEL, f"label {rec.get('label')}")
    need(rec["discs"][0]["tracks"][0].get("title") == TITLE_FIX, f"track 1 {rec['discs'][0]['tracks'][0].get('title')}")
    need(not any(f.get("path") == "IMG_0042.jpg" for f in rec["files"]), "the dropped photo in the record")
    need([x["pcm_id"] for d in rec["discs"] for x in d["tracks"]] == rip["tracks"], "PCM IDs of the record")
    # The audio on disk is the audio imported: a new import of the folder finds the same PCM IDs; the folder is a
    # shared library folder now.
    again = t.api("/api/import", {"path": str(folder)})["id"]
    for _ in range(600):
        x = t.api(f"/api/import/{again}")
        if x["state"] != "running":
            break
        app.idle()
    t.api(f"/api/import/{again}/discard", {})
    need(x["state"] == "ready", f"import again: {x['state']} {x.get('error')}")
    need([y["pcm_id"] for y in x["tracks"]] == rip["tracks"], "PCM IDs after the rewrite")
    need(x["sharing"] is None, f"sharing {x['sharing']}")
    t.guard(app)
    return f"signed {entry[:12]}: TITLE and DATE on disk, {bad.name} untouched, PCM IDs unchanged, folder shared; {msg}"


def check_review_edit(t):
    """Edit of the signed rip: filled in from the record (the tag the file did not take included), Sign as locked,
    "Sign replacement" off until a field changes; it signs a record that supersedes the first."""
    app = t.app
    if "entry" not in S.get("rip", {}):
        check_review_sign(t)
    rip = S["rip"]
    entry = rip["entry"]
    iid = open_review(t, f"Nav.editRelease({{ record: {js_str(entry)}, title: 'My Rip' }})")
    v = t.api(f"/api/import/{iid}")
    need(v["edit"] and v["supersedes"] == entry, f"edit {v['edit']}, supersedes {v['supersedes']}")
    app.wait("the record's author", "return !!d.shell().review.old;", 20)
    need(app.js("return d.find('review-sign').text;") == "Sign replacement", "Sign replacement")
    need(not app.js("return d.find('review-sign').enabled;"), "Sign replacement off before a change")
    need(not app.js("return d.find('review-sign-as').enabled;"), "Sign as locked")
    need(review(app, "return r.signAs;") == app.js("return App.mainKey();"), "signed as the author")
    signed = app.js("return d.find('review-signed').text;")
    need(signed.startswith("Signed by Bob · 20"), f"signed line {signed!r}")
    label = app.js("return d.find('review-field-label').text;")
    need(label == LABEL, f"label field {label!r}, node {v['release'].get('label')!r}")
    need(not app.has(name="review-discard"), "no Discard in Edit")
    need(not app.js("const c = d.find('review-share'); return !!c && c.visible;"), "no share box in Edit")
    need(warning(app) == "", f"a warning in Edit of a release in a shared folder: {warning(app)!r}")
    # The record carries the DATE the file could not take.
    f = node_tags(t, iid, rip["bad"])
    need(value_of(f, "DATE") == [DATE_ALL] and f["edited"], f"{rip['bad']}: DATE {value_of(f, 'DATE')}, edited {f['edited']}")
    shoot(t, "review-edit", iid, 2, then=lambda a: select_file(a, "tagsTable", rip["first"]))
    shoot(t, "review-edit-release", iid, 0, views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.fill("review-field-event", EVENT)
    app.key("Return")
    settle(app)
    need(app.js("return d.find('review-sign').enabled;"), "Sign replacement on after a change")
    app.click("review-sign")
    app.wait("signed and closed", "return !d.shell().review.visible;", 120)
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "signed", f"state {v['state']}")
    new = v["entry"]
    rec = t.api(f"/api/show/{new}")["records"][new]
    need(rec.get("supersedes") == entry, f"supersedes {rec.get('supersedes')}")
    need(rec.get("event") == EVENT and rec.get("label") == LABEL, f"event {rec.get('event')}, label {rec.get('label')}")
    need(rec["author"]["name"] == "Bob", f"author {rec['author']}")
    msg = app.js("return App.message;")
    need(msg.startswith("Signed a replacement record for "), f"status {msg!r}")
    t.guard(app)
    return f"edit {iid}: filled in, Sign as locked; {new[:12]} supersedes {entry[:12]}; {msg}"


def check_review_kept(t):
    """A file found only on signing to take no tags (a WAV file given after the import an ID3v2 frame that would be
    lost): the record is signed, the file is left as it is and the status line says so."""
    app = t.app
    d = work(t) / "Harbor Lights - Night Ferry"
    shutil.rmtree(d, ignore_errors=True)
    d.mkdir(parents=True)
    f = d / "01 - Night Ferry.wav"
    base = [text_frame("TIT2", "Night Ferry"), text_frame("TPE1", "Harbor Lights"), text_frame("TALB", "Night Ferry")]
    wav(f, id3(base))
    iid = open_review(t, f"Nav.importPath({js_str(str(d))})")
    reopen(app, iid, 2)
    need(not t.api(f"/api/import/{iid}")["blocked"], "the import is blocked")
    path = node_tags(t, iid, f.name)["path"]
    need(node_tags(t, iid, path)["writable"], f"{path} not writable on import")
    select_file(app, "tagsTable", path)
    shown = tag_rows(app)
    i = next(k for k, x in enumerate(shown) if x[0].upper() == "TITLE")
    app.fill("review-tag-value", "Night Ferry (Live)", index=i)
    settle(app)
    need(value_of(node_tags(t, iid, path), "TITLE") == ["Night Ferry (Live)"], "TITLE on the node")
    # Then an encrypted frame (no tag of the file's changes; written again, it would not be kept as it is).
    wav(f, id3(base + [("PRIV", b"\x81" + safe(6) + b"enc\0\x01\x02", 0x05)]))
    before = sha(f)
    app.click("review-share")
    need(not app.js("return d.find('review-share').checked;"), "share box off")
    app.click("review-sign")
    app.wait("signed and closed", "return !d.shell().review.visible;", 120)
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "signed", f"state {v['state']}")
    need(sha(f) == before, f"{f.name} changed")
    msg = app.js("return App.message;")
    need(msg == f"Signed Night Ferry. {f.name} keeps its old tags.", f"status {msg!r}")
    rec = t.api(f"/api/show/{v['entry']}")["records"][v["entry"]]
    titles = [x.get("title") for x in rec["discs"][0]["tracks"]]
    need(titles == ["Night Ferry (Live)"], f"record titles {titles}")
    t.guard(app)
    return f"review {iid}: {f.name} refused its tags on signing; {msg}"


def check_review_from_page(t):
    """Sign… on the page of a release in the library that no one signed (a rip copied into bob's inbox folder): the
    review opens; once signed without sharing, the page shows the record, with Edit… in place of Sign… and a warning
    that others cannot download it."""
    app = t.app
    inbox = Path(t.st["paths"]["bob_inbox"])
    d = inbox / "Page Rip"
    shutil.rmtree(d, ignore_errors=True)
    seed.copy(t.st["paths"]["second_rip"], d)
    t.api("/api/library/scan", {"path": str(inbox)})
    rel = None
    for _ in range(300):
        items = t.api("/api/browse?kind=releases&show=local&limit=500")["items"]
        rel = next((x for x in items if x.get("path") and Path(x["path"]) == d), None)
        if rel:
            break
        app.idle()
    need(rel is not None, f"{d} is not a local release")
    home(app)
    app.fill("search", rel["title"])
    app.wait("results", f"return Nav.query === {js_str(rel['title'])} && !d.find('results').loading;")
    app.idle()
    first_tile(app, f"x.r.id === {js_str(rel['id'])}")
    release_loaded(app, rel["id"])
    need(app.has(name="release-sign") and not app.has(name="release-edit"), "Sign… on a release no one signed")
    iid = open_review(t, "d.click(d.find('release-sign'))")
    v = t.api(f"/api/import/{iid}")
    need(v["path"] == str(d), f"review of {v['path']}")
    if app.js("const c = d.find('review-share'); return !!c && c.checked;"):
        app.click("review-share")
    app.click("review-sign")
    app.wait("signed and closed", "return !d.shell().review.visible;", 120)
    v = t.api(f"/api/import/{iid}")
    need(v["state"] == "signed", f"state {v['state']}")
    entry = v["entry"]
    msg = app.js("return App.message;")
    need(msg.startswith("Signed ") and msg.endswith("."), f"status {msg!r}")
    # The page: the same id, now the record.
    page = t.api(f"/api/release/{rel['id']}")
    need(page["class"] == "own" and page["record"] == entry, f"page {page['id']}: {page['class']}, {page.get('record')}")
    app.wait("the page showing the record", f"const pg = d.find('release-page'); return !!pg && pg.rid === {js_str(rel['id'])} "
             f"&& !!pg.r && pg.r.class === 'own' && pg.r.record === {js_str(entry)};", 30)
    app.idle()
    need(app.has(name="release-edit"), "no Edit… after signing")
    need(not app.has(name="release-sign"), "Sign… still shown after signing")
    # Signed without sharing its folder: the page says others cannot download it.
    warn = app.js("const x = d.find('release-unshared'); return x && d.shown(x) ? x.text : '';")
    need(warn == "Others cannot download this release: its folder is not shared.", f"the page's warning {warn!r}")
    t.guard(app)
    t.shoot("release-signed-here", views=[("light", (1440, 900)), ("dark", (800, 600))])
    return f"{rel['title']}: Sign… on its page → review {iid} → signed {entry[:12]}; the page shows Edit…; {msg}"
