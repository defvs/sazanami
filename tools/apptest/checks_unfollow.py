"""Leaving a feed (SPEC §6): bob follows and trusts alice and holds a download of hers; unfollowed and untrusted from
her page, her feed leaves bob's Library but for the releases he holds a track of, and a sync does not bring it back;
followed again, it comes back. A feed left while the node was stopped (an unfollow by an earlier version: the follow
gone, the entries still there) goes when the node starts. Runs last: it changes what bob follows."""

import json
import sqlite3
import time
from pathlib import Path

from checks_downloads import jobs, ready, wait_api
from checks_library import chip, home
from driver import need
from helpers import js_str

ORDER = 95
STEPS = ["unfollow_clean", "unfollow_leftovers"]

VIEWS = [("light", (1440, 900)), ("dark", (800, 600))]


def by_alice(t):
    """alice's releases as bob's node gives them: {title: held tracks}."""
    key = t.st["nodes"]["alice"]["key"]
    items = t.api(f"/api/browse?kind=releases&by={key}&limit=200")["items"]
    return {x["title"]: x["held_tracks"] for x in items}


def key_info(t):
    return t.api(f"/api/key/{t.st['nodes']['alice']['key']}")


def alice_page(app, t):
    home(app)
    key = t.st["nodes"]["alice"]["key"]
    app.open("user", key, "const p = d.find('user-page'); return !!p && !!p.u;")
    app.wait("her releases", "const p = d.find('user-page'); return !!p && !!p.u && !p.busy;", 30)
    app.idle()


def shown_titles(app):
    return sorted(app.js("""const s = d.find('user-releases'); if (!s) return [];
        return d.all(s).filter((x) => x.objectName === 'release-tile' && d.shown(x) && !!x.r).map((x) => x.r.title);"""))


def sync_until(t, what, fn, timeout=120):
    """Sync rounds until `fn()` holds."""
    end = time.time() + timeout
    while True:
        t.api("/api/sync", {})
        v = fn()
        if v:
            return v
        need(time.time() < end, f"timed out waiting for {what}")
        time.sleep(1)


def hostile_title(t):
    return t.st["records"]["hostile"]["title"]


def check_unfollow_clean(t):
    """Follow and trust alice, a download of hers; Unfollow and Stop trusting on her page: only what bob holds a track
    of stays, a sync round takes nothing back; Follow: her feed comes back."""
    app = t.app
    key = t.st["nodes"]["alice"]["key"]
    if not any(x["key"] == key for x in t.api("/api/follows")["following"]):
        t.api("/api/follow", {"key": key})
    if not key_info(t).get("you_trust"):
        t.api("/api/trust", {"key": key})
    for short in ("harbor_alice", "tides", "hostile"):
        ready(t, short)
    hostile = hostile_title(t)
    rels = sync_until(t, "alice's releases at bob's", lambda: (lambda r: r if hostile in r else None)(by_alice(t)))
    if not any(rels.values()):
        # Not downloaded by the Downloads checks (run alone): Collected Tides, whole.
        tides = ready(t, "tides")
        job = t.api("/api/get", {"target": tides["version"], "record": tides["record"]})
        done = wait_api("the download done", lambda: next((j for j in jobs(t) if j.get("id") == job["id"]
                                                            and j["state"] in ("done", "failed", "cancelled")), None),
                        240, 1)
        need(done["state"] == "done", f"the download: {done['state']} {done.get('error')}")
        rels = wait_api("the download in the Library", lambda: (lambda r: r if any(r.values()) else None)(by_alice(t)),
                        60, 0.5)
    held = sorted(k for k, v in rels.items() if v)
    need(rels.get(hostile) == 0, f"bob holds a track of {hostile}: {rels}")
    alice_page(app, t)
    need(app.js("return d.find('user-trust').text;") == "Stop trusting" and app.has(name="user-unfollow"),
         "alice's page: not followed and trusted")
    app.wait("her releases shown", f"const s = d.find('user-releases'); return !!s && d.all(s).filter((x) => "
             f"x.objectName === 'release-tile' && !!x.r).length >= {len(rels)};", 30)
    before = shown_titles(app)
    t.shoot("unfollow-before", views=VIEWS)
    home(app)
    chip(app, "releases")
    t.shoot("unfollow-library-before", views=[("light", (1440, 900))])

    # Unfollow (asked), then Stop trusting, on her page.
    alice_page(app, t)
    app.click("user-unfollow")
    app.wait("the question", "return d.shell().msgBox.visible;")
    app.click("msgbox-ok")
    app.wait("unfollowed", "return !!d.find('user-follow') && d.find('user-trust').enabled;", 30)
    still = by_alice(t)
    need(still.keys() == rels.keys(), f"unfollowed but trusted: {sorted(still)} of {sorted(rels)}")
    app.click("user-trust")
    app.wait("untrusted", "return d.find('user-trust').text === 'Trust';", 30)
    after = wait_api("her feed gone", lambda: (lambda r: r if sorted(r) == held else None)(by_alice(t)), 30, 0.3)
    alice_page(app, t)
    want = js_str(json.dumps(held, separators=(",", ":"), ensure_ascii=False))
    app.wait("the releases left", "const s = d.find('user-releases'); if (!s) return false; return JSON.stringify("
             "d.all(s).filter((x) => x.objectName === 'release-tile' && d.shown(x) && !!x.r).map((x) => x.r.title)"
             f".sort()) === {want};", 30)
    t.shoot("unfollow-after", views=VIEWS)
    home(app)
    chip(app, "releases")
    t.shoot("unfollow-library-after", views=[("light", (1440, 900))])
    library = t.api("/api/browse?kind=releases&limit=500")["items"]
    need(not any(x["title"] == hostile for x in library), f"{hostile} still in the Library")
    # Not replicated: a sync round takes none of it back.
    t.api("/api/sync", {})
    time.sleep(2)
    t.api("/api/sync", {})
    need(sorted(by_alice(t)) == held, f"synced back while unfollowed: {sorted(by_alice(t))}")

    # Followed again: her feed comes back.
    alice_page(app, t)
    app.click("user-follow")
    app.wait("followed", "return !!d.find('user-unfollow');", 30)
    back = sync_until(t, "her feed back", lambda: (lambda r: r if r.keys() == rels.keys() else None)(by_alice(t)))
    home(app)
    return (f"before: {len(before)} releases on her page ({', '.join(before)}); unfollowed and untrusted: "
            f"{', '.join(after) or 'none'} left (held tracks: {', '.join(f'{k} {v}' for k, v in after.items())}); "
            f"a sync took nothing back; followed again: {len(back)} back")


def follow_rows(db):
    c = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=30)
    try:
        return {r[0] for r in c.execute("SELECT key FROM follows")}
    finally:
        c.close()


def check_unfollow_leftovers(t):
    """alice followed (not trusted) and her feed held; the node stopped, the follow deleted in its database (as an
    unfollow by an earlier version left it): when the node starts, her feed goes but for what bob holds."""
    key = t.st["nodes"]["alice"]["key"]
    db = Path(t.bob["data_dir"]) / "store.sqlite"
    if key_info(t).get("you_trust"):
        t.api("/api/untrust", {"key": key})
    if any(x["key"] == key for x in t.api("/api/follows")["following"]):
        t.api("/api/unfollow", {"key": key})
    without = follow_rows(db)
    t.api("/api/follow", {"key": key})
    new = follow_rows(db) - without
    need(len(new) == 1, f"follow rows added: {len(new)}")
    raw = new.pop()
    hostile = hostile_title(t)
    rels = sync_until(t, "her feed", lambda: (lambda r: r if hostile in r else None)(by_alice(t)))
    held = sorted(k for k, v in rels.items() if v)

    # The app closed, the node stopped, the follow deleted.
    t.close(t.app)
    node = t.st["_nodes"]["bob"]
    node.stop()
    c = sqlite3.connect(db, timeout=30)
    try:
        with c:
            c.execute("DELETE FROM follows WHERE key = ?", (raw,))
        stored = c.execute("SELECT count(*) FROM entries WHERE author = ?", (raw,)).fetchone()[0]
    finally:
        c.close()
    log = Path(t.bob["data_dir"]) / "daemon.log"
    at = log.stat().st_size
    node.start()
    api = node.api()
    t.bob["api"], t.bob["pid"] = f"http://{api['addr']}", node.proc.pid
    t.api.base = t.bob["api"]
    t.api.token = Path(t.bob["token_file"]).read_text().strip()
    c = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=30)
    try:
        # Her public feed: her group entries stay (SPEC §13 validity 6) when groups_remove removed her before.
        left, loose = c.execute("SELECT count(*), coalesce(sum(kept = 0 AND cached = 0 AND grp IS NULL), 0) "
                                "FROM entries WHERE author = ?", (raw,)).fetchone()
    finally:
        c.close()
    need(loose == 0, f"{loose} of alice's feed entries not kept after the start")
    with open(log, "rb") as f:
        f.seek(at)
        logged = [ln for ln in f.read().decode(errors="replace").splitlines() if "no longer replicated" in ln]
    need(logged, "the node did not log the feed it dropped")
    t.app = t.open(t.bob["data_dir"], "app")
    t.connected(t.app, 60)
    after = by_alice(t)
    need(sorted(after) == held, f"after the start: {sorted(after)}, held {held}")
    alice_page(t.app, t)
    t.shoot("unfollow-leftovers", views=VIEWS)
    home(t.app)
    return (f"{stored} entries of alice's left with no follow; after the start {left} (kept, cached or her group's): "
            f"{', '.join(held)} in the Library, {len(rels) - len(held)} gone; logged: {logged[-1].strip()[-90:]}")
