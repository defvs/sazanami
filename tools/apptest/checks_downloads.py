"""Checks of the download window (name template and the node's example line, extras, tracks, a ZIP, tracks of
several releases), the Downloads tab (filters with counts, a slow download paused, resumed and cancelled, its
details, Clear finished, an upload to a peer), the text window, and a slow download's bar on its release page. What
the app shows is compared with what bob's node answers."""

import json
import re
import time

from driver import Fail, need
from helpers import js_str

ORDER = 50
STEPS = ["download_window", "download_tracks", "downloads_tab", "uploads", "text_window", "release_progress"]

TEMPLATE = "%artist%/%album%/%tracknum% %track%"


def wait_api(what, fn, timeout=60, every=0.3):
    end = time.time() + timeout
    while time.time() < end:
        try:
            v = fn()
        except Fail:
            v = None
        if v:
            return v
        time.sleep(every)
    raise Fail(f"timed out waiting for {what}")


def release(t, version):
    try:
        return t.api(f"/api/release/{version}")
    except Fail:
        return None


def following(t, *names):
    """bob follows these nodes and holds their records (as the Settings checks leave it; done here when run alone)."""
    have = {x["key"] for x in t.api("/api/follows")["following"]}
    for n in names:
        key = t.st["nodes"][n]["key"]
        if key not in have:
            t.api("/api/follow", {"key": key})
    t.api("/api/sync", {})


def ready(t, short):
    """A seeded record's release as bob's node gives it, once synced."""
    v = t.st["records"][short]["version"]
    return wait_api(f"{short} at bob's", lambda: release(t, v), 120, 1)


def window(app):
    app.wait("the download window", "const w = d.find('download-tracks'); return !!w && w.count > 0;", 30)
    app.idle()


def example(app):
    return app.js("return d.find('download-example').text;")


def name_answer(t, rel, template, tracks=(), zip_=False):
    return t.api("/api/name", {"template": template, "target": rel["version"], "record": rel["record"],
                               "tracks": list(tracks), "zip": zip_})


def jobs(t):
    return t.api("/api/downloads")["downloads"]


def check_download_window(t):
    """A whole release: the tracks, the footer, the example line as the node gives it for the template typed (a bad
    template's error), extras, a ZIP; then the download, by the template, done."""
    app = t.app
    following(t, "alice", "carol")
    rel = ready(t, "harbor_alice")
    conf = t.api("/api/settings")["settings"]
    # From the library (the Settings tab has a name template field of its own).
    app.js(f"d.closePopups(); Nav.reset(); Nav.downloadRequested({js_str(rel['id'])}, []); return true;")
    window(app)
    n = rel["tracks"]
    need(app.js("return d.find('download-tracks').count;") == n, "tracks listed")
    need(app.js("return d.find('download-tracks').checkedCount;") == n, "every track ticked")
    need(app.js("return d.find('download-heading').text;") == "Download " + rel["title"], "heading")
    need(app.js("return d.find('download-to').text;") == conf["download_dir"], "Save to")
    want = name_answer(t, rel, conf["download_name"])
    app.wait("the example", f"return d.find('download-example').text === {js_str(want['example'] or '')};", 15)
    # The template: the example follows it.
    app.fill("template-field", TEMPLATE)
    want = name_answer(t, rel, TEMPLATE)
    need(want["example"], f"no example from the node: {want}")
    app.wait("the example", f"return d.find('download-example').text === {js_str(want['example'])};", 15)
    first = want["example"]
    app.fill("template-field", "%bogus%")
    bad = name_answer(t, rel, "%bogus%")["error"]
    need(bad, "the node took a bad template")
    # Shown without the list of placeholders (they are under the field).
    bad = re.sub(r"; the placeholders are .*$", "", re.sub(r"^download_name: ", "", bad))
    bad = bad[:1].upper() + bad[1:]
    app.wait("the error", f"return d.find('download-example').text === {js_str(bad)};", 15)
    app.fill("template-field", TEMPLATE)
    app.wait("the example", f"return d.find('download-example').text === {js_str(first)};", 15)
    # Extras: Some shows the kinds the release has.
    kinds = sorted({f["role"] for f in rel["files"] if f["role"] != "audio"})
    app.js("const c = d.find('download-extras'); c.value = 'some'; c.picked('some'); return true;")
    app.idle()
    shown = app.js("return d.all().filter((x) => x.objectName.startsWith('download-kind-') && d.shown(x)).length;")
    need(shown == len(kinds), f"{shown} kinds shown for {kinds}")
    corrections = len(rel.get("corrections") or [])
    if corrections:
        need(app.js("return d.find('download-corrections-table').count;") == corrections, "corrections listed")
    t.shoot("download-window", window="download-window")
    app.js("const c = d.find('download-extras'); c.value = 'auto'; c.picked('auto'); return true;")
    # A track unticked: the footer.
    pcm = app.js("return d.find('download-tracks').rowAt(0).pcm_id;")
    app.js(f"d.find('download-tracks').setChecked({js_str(pcm)}, false); return true;")
    app.idle()
    foot = app.js("return d.find('download-count').text;")
    need(foot.startswith(f"{n - 1} tracks · "), f"footer {foot!r}")
    one = name_answer(t, rel, TEMPLATE, [x["pcm_id"] for d in rel["discs"] for x in d["tracks"] if x["pcm_id"] != pcm])
    app.wait("the example", f"return d.find('download-example').text === {js_str(one['example'])};", 15)
    # A ZIP: every track, the ZIP's name.
    app.click("download-zip")
    app.idle()
    need(app.js("return d.find('download-tracks').checkedCount;") == n, "a ZIP is every track")
    z = name_answer(t, rel, "", zip_=True)
    app.wait("the ZIP's name", f"return d.find('download-example').text === {js_str(z['example'])};", 15)
    t.shoot("download-window-zip", window="download-window", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("download-zip")
    app.idle()
    before = {j.get("id") for j in jobs(t)}
    app.click("download-ok")
    app.wait("the window closed", "return !d.find('download-tracks');", 60)
    job = wait_api("the job", lambda: next((j for j in jobs(t) if j.get("id") not in before), None), 30)
    need(job.get("name") == TEMPLATE and job.get("what") == "release", f"the job: name {job.get('name')!r}, what {job.get('what')!r}")
    done = wait_api("the download done", lambda: next((j for j in jobs(t) if j.get("id") == job["id"] and j["state"] in ("done", "failed", "cancelled")), None), 240, 1)
    need(done["state"] == "done", f"the download: {done['state']} {done.get('error')}")
    out = done.get("output") or done.get("out_dir")
    return f"{n} tracks, example lines as /api/name gives them (template, one track less, ZIP), a bad template's error shown, {len(kinds)} extra kinds, {corrections} corrections; downloaded by the template into {out}"


def check_download_tracks(t):
    """Tracks of two releases: one window, the release column, one job per release."""
    app = t.app
    following(t, "alice")
    harbor, tides = ready(t, "harbor_alice"), ready(t, "tides")
    first = harbor["discs"][0]["tracks"][0]
    other = next(x for d in tides["discs"] for x in d["tracks"] if x["pcm_id"] != first["pcm_id"])
    rows = [first, other]
    app.js(f"d.closePopups(); Nav.reset(); Nav.downloadTracks({json.dumps(rows)}); return true;")
    window(app)
    need(app.js("return d.find('download-heading').text;") == "Download 2 tracks", "heading")
    need(not app.js("return !!d.find('download-zip');"), "a ZIP is offered for several releases")
    app.wait("the example", "return d.find('download-example').text !== '';", 15)
    t.shoot("download-window-tracks", window="download-window", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    before = {j.get("id") for j in jobs(t)}
    app.click("download-ok")
    app.wait("the window closed", "return !d.find('download-tracks');", 60)
    new = wait_api("two jobs", lambda: [j for j in jobs(t) if j.get("id") not in before] if len([j for j in jobs(t) if j.get("id") not in before]) >= 2 else None, 30)
    need(len(new) == 2 and all(j["what"] == "tracks" for j in new), f"jobs: {[(j.get('title'), j.get('what')) for j in new]}")
    need({j["version"] for j in new} == {harbor["version"], tides["version"]}, "one job per release")
    return f"2 tracks of 2 releases: 2 jobs ({', '.join(j['title'] for j in new)})"


def tab_row(app, key, field):
    return app.js(f"const t = d.find('dl-table'); const m = t.model; const i = m.indexOf({js_str(key)}); if (i < 0) return null; return m.get(i)[{js_str(field)}];")


def check_downloads_tab(t):
    """Long Crossing from carol (slow): shown selected, its details (General, Peers, Files, Pieces); paused, resumed
    and cancelled (after a question); the filters and their counts; Clear finished."""
    app = t.app
    following(t, "carol")
    rel = ready(t, "long")
    job = t.api("/api/get", {"target": rel["version"], "record": rel["record"]})
    jid = job["id"]
    key = f"d:{jid}"
    app.js(f"d.closePopups(); Nav.jobShown({js_str(str(jid))}); return true;")
    app.wait("the Downloads tab", f"return Nav.tab === 1 && !!d.find('dl-table') && d.find('downloads-tab').selKey === {js_str(key)};", 15)
    app.wait("the row", f"const t = d.find('dl-table'); return t.current >= 0 && t.model.keyAt(t.current) === {js_str(key)};", 20)
    wait_api("pieces arriving", lambda: (t.api(f"/api/downloads/{jid}").get("bytes_done") or 0) > 0, 90, 0.5)
    app.wait("progress", f"const m = d.find('dl-table').model; const r = m.get(m.indexOf({js_str(key)})); return r.frac > 0 && r.down > 0;", 20)
    app.wait("the details", "const g = d.find('downloads-tab').detail; return !!g && !!g.pieces;", 15)
    facts = app.js("return d.findAll('fact-name').map((x) => x.row[0]);")
    need("Saved to" in facts and "Pieces" in facts, f"General: {facts}")
    t.shoot("downloads")
    app.click("dl-tab-peers")
    app.wait("the peers", "return d.find('dl-peers').count > 0;", 20)
    detail = t.api(f"/api/downloads/{jid}")
    t.shoot("downloads-peers", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("dl-tab-files")
    app.wait("the files", f"return d.find('dl-files').count === {len(detail['files'])};", 20)
    t.shoot("downloads-files", views=[("light", (800, 600)), ("dark", (1440, 900))])
    app.click("dl-tab-pieces")
    app.wait("the pieces", "return d.find('dl-pieces-count').text.indexOf(' pieces of ') > 0;", 20)
    t.shoot("downloads-pieces", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    app.click("dl-tab-general")
    # Pause, the filter, resume.
    app.click("dl-pause")
    wait_api("paused", lambda: t.api(f"/api/downloads/{jid}")["state"] == "paused", 30)
    app.wait("Paused", f"return d.find('downloads-tab').sel.state === 'paused' && d.find('dl-resume').enabled;", 15)
    counts = app.js("return JSON.parse(d.find('dl-table').model.counts);")
    need(counts.get("paused", 0) >= 1, f"counts {counts}")
    app.click("dl-state-paused")
    app.wait("the paused filter", "return d.find('dl-table').model.filter === 'paused';", 10)
    shown = app.js("const m = d.find('dl-table').model; const out = []; for (let i = 0; i < m.count; i++) out.push(m.get(i).state); return out;")
    need(shown and all(s == "paused" for s in shown), f"the paused filter shows {shown}")
    t.shoot("downloads-paused", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    app.click("dl-state-all")
    app.click("dl-resume")
    wait_api("running", lambda: t.api(f"/api/downloads/{jid}")["state"] == "running", 30)
    # Counts against the node.
    node = jobs(t)
    states = {}
    for j in node:
        states[j["state"]] = states.get(j["state"], 0) + 1
    app.wait("the counts", f"const c = JSON.parse(d.find('dl-table').model.counts); return c.done === {states.get('done', 0)} && c.downloading >= {states.get('running', 0)};", 15)
    # Cancel, after a question.
    app.click("dl-cancel")
    app.wait("the question", "return !!d.find('msgbox-ok');", 10)
    q = app.js("return d.find('msgbox-heading').text;")
    title = t.api(f"/api/downloads/{jid}")["title"]
    need(q == f"Cancel the download of {title}?", f"question {q!r}")
    t.shoot("downloads-cancel-question", window="msgbox", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    app.click("msgbox-ok")
    wait_api("cancelled", lambda: t.api(f"/api/downloads/{jid}")["state"] == "cancelled", 30)
    app.wait("Cancelled", f"return d.find('downloads-tab').sel.state === 'cancelled';", 15)
    # Clear finished.
    app.click("dl-clear")
    wait_api("cleared", lambda: not any(j["state"] in ("done", "failed", "cancelled") for j in jobs(t)), 20)
    app.wait("the table cleared", "const m = d.find('dl-table').model; for (let i = 0; i < m.count; i++) { const s = m.get(i).state; if (s === 'done' || s === 'failed' || s === 'cancelled') return false; } return true;", 15)
    need(not app.js("return d.find('dl-clear').enabled;"), "Clear finished still enabled")
    return f"Long Crossing: selected on start, details (General, {len(detail['peers'])} peers, {len(detail['files'])} files, {detail['pieces']['total']} pieces), paused and filtered, resumed, cancelled after {q!r}; counts as the node's; cleared"


def check_uploads(t):
    """alice fetches bob's own release: an Uploading row with its peer, then Idle."""
    from apptest import Api

    app = t.app
    alice = Api(t.st["nodes"]["alice"])
    bob_key = t.st["nodes"]["bob"]["key"]
    if not any(x["key"] == bob_key for x in alice("/api/follows")["following"]):
        alice("/api/follow", {"key": bob_key})
    rec = t.st["records"]["morning_bob"]
    def at_alice():
        alice("/api/sync", {})
        try:
            return alice(f"/api/release/{rec['version']}")
        except Fail:
            return None
    wait_api("bob's record at alice's", at_alice, 120, 2)
    alice("/api/get", {"target": rec["version"]})
    app.js("d.closePopups(); Nav.tab = 1; d.find('downloads-tab').setFilter('uploading'); return true;")
    up = wait_api("bob's upload", lambda: next((u for u in t.api("/api/uploads")["uploads"] if u.get("version") == rec["version"]), None), 120, 0.5)
    key = f"u:{up['id']}"
    app.wait("the upload row", f"return d.find('dl-table').model.indexOf({js_str(key)}) >= 0;", 20)
    app.js(f"const t = d.find('dl-table'); t.select(t.model.indexOf({js_str(key)})); return true;")
    app.wait("selected", f"return d.find('downloads-tab').selKey === {js_str(key)};", 10)
    facts = app.js("return d.findAll('fact-name').map((x) => x.row[0]);")
    need("Release" in facts and "Uploaded" in facts, f"General of an upload: {facts}")
    app.click("dl-tab-peers")
    app.wait("its peer", "return d.find('dl-peers').count > 0;", 20)
    t.shoot("uploads", views=[("light", (1440, 900)), ("dark", (1440, 900))])
    app.click("dl-tab-general")
    app.js("d.find('downloads-tab').setFilter('all'); return true;")
    return f"alice's fetch of {rec['title']}: an upload row ({up['state']}, {up['sent']} bytes sent), its peer listed"


def check_text_window(t):
    """A release's log as text, as the node decodes it."""
    app = t.app
    following(t, "alice")
    rel = ready(t, "harbor_alice")
    log = next((f for f in rel["files"] if f["role"] == "log"), None)
    need(log, "Harbor Lights has no log")
    want = t.api("/api/files/fetch", {"record": rel["record"], "paths": [log["path"]]})
    blob = next(f for f in want["files"] if f["path"] == log["path"])["blob"]
    text = t.api(f"/api/text/{blob}")["text"]
    app.js(f"d.closePopups(); Nav.textRequested({js_str(rel['id'])}, {js_str(log['path'])}); return true;")
    app.wait("the text", "const v = d.find('text-view'); return !!v && v.text !== '';", 60)
    need(app.js("return d.find('text-view').text;") == text, "the text is not the node's")
    need(app.js("return d.find('text-path').text;") == log["path"], "the path")
    t.shoot("text-window", window="text-window")
    app.js("d.closePopups(); return true;")
    return f"{log['path']}: {len(text)} characters as /api/text gives them"


PCT = re.compile(r"^(?:Paused · )?(\d+(?:\.\d)?) %")


def check_release_progress(t):
    """Long Crossing from carol (slow), on its release page: the bar and its percentage follow the bytes held (as
    `GET /api/downloads/{id}` gives them), never more than 3 s behind, never go back and never pass 100 %; once the
    job is done the bar goes and the page is the held release's. The samples go to release_progress.json."""
    from checks_library import release_loaded
    app = t.app
    following(t, "carol")
    rel = ready(t, "long")
    job = t.api("/api/get", {"target": rel["version"], "record": rel["record"]})
    jid = job["id"]
    app.js(f"d.closePopups(); Nav.reset(); Nav.open('release', {js_str(rel['id'])}); return true;")
    release_loaded(app, rel["id"])
    app.wait("the bar", "const b = d.find('release-job-bar'); return !!b && d.shown(b);", 60)
    probe = """const pg = d.find('release-page'); const b = d.find('release-job-bar'); const x = d.find('release-job-text');
        return {state: pg && pg.job ? pg.jobState(pg.job) : '', shown: !!b && d.shown(b), value: b ? b.value : -1,
                text: x ? x.text : '', held: !!pg && !!pg.r && !!pg.r.path};"""
    start = time.time()
    samples = []
    shot_mid = shot_rebuild = False
    while time.time() - start < 400:
        ui = app.js(probe)
        seen = time.time() - start
        node = t.api(f"/api/downloads/{jid}")
        now = time.time() - start
        total = node.get("bytes_total") or 0
        frac = min(1.0, (node.get("bytes_done") or 0) / total) if total else 0.0
        samples.append((seen, ui, node["state"], frac, now))
        if ui["shown"]:
            need(0 <= ui["value"] <= 1, f"bar at {ui['value']}")
            m = PCT.match(ui["text"])
            if ui["state"] in ("running", "paused"):
                need(m, f"the bar's line {ui['text']!r}")
                need(float(m.group(1)) <= 100.0, f"the bar's line {ui['text']!r}")
                need(abs(float(m.group(1)) - ui["value"] * 100) < 0.11, f"{ui['text']!r} for a bar at {ui['value']}")
        if not shot_mid and ui["state"] == "running" and 0.3 <= ui["value"] <= 0.7:
            t.shoot("release-downloading", views=[("light", (1440, 900)), ("dark", (800, 600))])
            shot_mid = True
        if not shot_rebuild and ui["state"] == "rebuilding" and ui["shown"]:
            t.shoot("release-rebuilding", views=[("light", (1440, 900))])
            shot_rebuild = True
        if node["state"] in ("done", "failed", "cancelled"):
            break
        time.sleep(0.25)
    (t.scratch / "release_progress.json").write_text(json.dumps(
        [{"ui_at": a, "ui": u, "state": st, "node_frac": f, "node_at": n} for a, u, st, f, n in samples]))
    need(samples[-1][2] == "done", f"job {samples[-1][2]}")
    # The bar never went back.
    running = [(at, ui["value"], frac) for at, ui, st, frac, _ in samples if ui["shown"] and ui["state"] == "running"]
    need(len(running) >= 20, f"{len(running)} samples while running")
    for (_, a, _), (at, b, _) in zip(running, running[1:]):
        need(b >= a - 1e-9, f"the bar went back from {a:.4f} to {b:.4f} at {at:.1f} s")
    off = max(abs(v - f) for _, v, f in running)
    # It follows the node's count: the bar shows at least what the node had LAG seconds before (the page asks every
    # second; a slow answer may take another). Time spent taking stills counts too, so this is a bound on lag only.
    lag = 3.0
    nodes = [(n, f) for _, _, st, f, n in samples if st == "running"]
    late = []
    for at, v, _ in running:
        before = [f for n, f in nodes if n <= at - lag]
        if before and v < before[-1] - 1e-9:
            late.append(f"{v:.4f} at {at:.1f} s, the node at {before[-1]:.4f} {lag:.0f} s before")
    need(not late, f"the bar fell behind {len(late)} times, first {late[0] if late else ''}")
    moves = sum(1 for (_, a, _), (_, b, _) in zip(running, running[1:]) if b != a)
    # The node's own longest stretch without a new byte while running (pieces arrive in bursts).
    still, since, last = 0.0, None, None
    for n, f in nodes:
        if last is None or f != last:
            since, last = n, f
        still = max(still, n - since)
    # Done: the page is the held release's, without the bar.
    app.wait("the held release", "const pg = d.find('release-page'); const b = d.find('release-job-bar'); return !!pg && !!pg.r && !!pg.r.path && !(b && d.shown(b));", 30)
    t.shoot("release-downloaded", views=[("light", (1440, 900)), ("dark", (800, 600))])
    top = max(float(PCT.match(ui["text"]).group(1)) for _, ui, _, _, _ in samples
              if ui["shown"] and ui["state"] == "running" and PCT.match(ui["text"]))
    # Lines saying why nothing arrives (not a speed).
    waits = sorted({ui["text"].split(" · ", 1)[1] for _, ui, _, _, _ in samples
                    if ui["shown"] and ui["state"] == "running" and " · " in ui["text"] and not ui["text"].endswith("/s")})
    return (f"Long Crossing in {samples[-1][0]:.0f} s: {len(running)} samples running, {moves} moves of the bar, "
            f"never {lag:.0f} s behind the node, at most {off * 100:.1f} points from its count at the same moment, the node "
            f"still for {still:.1f} s at most, top {top} %"
            + (", rebuilding shown" if shot_rebuild else "") + (f"; waiting lines {waits}" if waits else ""))

