"""Checks of the desktop app's bug-hunt findings (APPS-…), one step each; run with `--only hunt_6,hunt_16,…`.

- hunt_6: Next on a peer's release keeps the tracks its preview already fetched.
- hunt_16: the Restore and Revoke windows show a busy sign and can't be cancelled or closed while they work, and show
  their outcome.
- hunt_18: a late preview or release answer doesn't start the previous queue's track.
- hunt_26: the "connected, loading" screen's error has a Try again button that loads again.
- hunt_30: after a partly failed download of several releases, Download again doesn't start the others twice.
- hunt_33: a tag typed just before the review window closes reaches the node.
"""

import json
import os
import shlex
import shutil
import time
import urllib.parse
from pathlib import Path

import checks_review as review
from checks_backup import ONE, open_restore, restore_window, section
from checks_downloads import following, jobs, ready, wait_api, window
from checks_setup import words_of
from driver import App, Fail, need
from helpers import js_str, szn

ORDER = 98
STEPS = ["hunt_6", "hunt_16", "hunt_18", "hunt_26", "hunt_30", "hunt_33"]
# They need the world just as seeded (Long Crossing and Collected Tides not held, the review not opened yet): run only
# when `--only` names them.
NAMED_ONLY = True

# Seconds the slow `szn` waits before it runs: a restore or revoke stays busy that long.
SLOW = 6


# ---------------------------------------------------------------------------------------------------------------
# Helpers


def release_rows(t, title):
    """A release found by title, as `/api/release` gives it, and its tracks as the player and the download window take
    them (each with its release)."""
    rows = t.api("/api/browse?" + urllib.parse.urlencode({"kind": "releases", "q": title, "limit": 5}))["items"]
    rows = [r for r in rows if r["title"] == title]
    need(rows, f"{title} not found")
    rid = str(rows[0]["id"])
    base, _, rec = rid.partition("?record=")
    rel = t.api(f"/api/release/{urllib.parse.quote(base, safe='')}" + (f"?record={urllib.parse.quote(rec)}" if rec else ""))
    tracks = []
    for d in rel.get("discs") or []:
        for x in d.get("tracks") or []:
            if not x.get("release"):
                x = dict(x, release={"id": rel.get("id") or rid, "record": rel.get("record"), "title": rel.get("title"),
                                     "artist": rel.get("artist"), "year": rel.get("year")})
            tracks.append(x)
    need(tracks, f"{title}: no tracks")
    return rid, rel, tracks


def track_state(t, pcm):
    return t.api(f"/api/play/{pcm}/state")


def stop_player(t, app):
    app.js("Player.stop(); return true;")
    app.wait("the player stopped", "return !Player.active;", 10)
    t.api("/api/preview/stop", {})


def slow_app(t, name):
    """An app on bob's node whose `szn` (the one beside it) starts SLOW seconds late."""
    d = t.data / "slowbin"
    shutil.rmtree(d, ignore_errors=True)
    d.mkdir(parents=True)
    try:
        os.link(t.bin / "sazanami", d / "sazanami")
    except OSError:
        shutil.copy2(t.bin / "sazanami", d / "sazanami")
    w = d / "szn"
    w.write_text(f"#!/bin/sh\nsleep {SLOW}\nexec {shlex.quote(str(t.bin / 'szn'))} \"$@\"\n")
    w.chmod(0o755)
    app = App(d / "sazanami", t.bob["data_dir"], t.data / "config" / name, t.scratch / f"{name}.log", scale=t.scale)
    t.apps.append(app)
    t.connected(app, 60)
    return app


def alice_backup(t):
    """A backup file of another identity than bob's (alice's)."""
    f = t.scratch / "hunt-alice.szbackup"
    if not f.exists():
        szn(t, "backup", "save", f, data_dir=t.st["nodes"]["alice"]["data_dir"])
    return f


def busy_sign(app, sign):
    """Whether the window's busy sign shows and turns."""
    return app.js(f"const b = d.find({js_str(sign)}); return !!b && d.shown(b) && b.running;")


def busy_checks(app, w, cancel, problems, what):
    """While the window works: Cancel is off and the window does not close. True when it is still open."""
    need(app.js(f"return {w}.busy;"), f"{what}: not busy after the click")
    if app.js(f"return d.find({js_str(cancel)}).enabled;"):
        problems.append(f"{what}: Cancel is enabled while it works")
    app.js(f"{w}.close(); return true;")
    app.frame()
    if not app.js(f"return {w}.visible;"):
        problems.append(f"{what}: the window closed while it works")
        return False
    if not app.js(f"return {w}.busy;"):
        problems.append(f"{what}: closing the window stopped waiting for the outcome")
    return True


# ---------------------------------------------------------------------------------------------------------------
# APPS-6: Next keeps the tracks fetched ahead


def check_hunt_6(t):
    app = t.app
    following(t, "carol")
    ready(t, "long")
    _, _, rows = release_rows(t, "Long Crossing")
    need(len(rows) >= 3 and not any(r.get("held") for r in rows), "Long Crossing: on the network, 3 tracks or more")
    t1, t2 = rows[0]["pcm_id"], rows[1]["pcm_id"]
    t.api("/api/preview/stop", {})
    try:
        app.js(f"Player.play({json.dumps(rows)}, 0); return true;")
        # Track 2 half here (Long Crossing comes slowly: a track from nothing takes seconds).
        s2 = wait_api("track 2 half fetched", lambda: (s := track_state(t, t2))["size"] and s["ready"] * 2 >= s["size"] and s, 240, 0.3)
        before = {t1: track_state(t, t1)["ready"], t2: s2["ready"]}
        app.js("Player.next(); return true;")
        low = dict(before)
        end = time.time() + 4
        while time.time() < end:
            for p in (t1, t2):
                low[p] = min(low[p], track_state(t, p)["ready"])
            time.sleep(0.1)
        need(low[t2] >= before[t2], f"track 2 fetched again: {before[t2]} bytes before Next, {low[t2]} after")
        need(low[t1] >= before[t1], f"track 1 thrown away: {before[t1]} bytes before Next, {low[t1]} after")
        app.wait("track 2 playing", "return Player.index === 1 && Player.state === 'playing';", 60)
    finally:
        stop_player(t, app)
    return f"Next on Long Crossing: track 2 kept its {before[t2]} bytes, track 1 its {before[t1]}; track 2 plays"


# ---------------------------------------------------------------------------------------------------------------
# APPS-16: Restore and Revoke while they work


def check_hunt_16(t):
    app = slow_app(t, "hunt-slow")
    problems = []
    try:
        root = Path(t.bob["data_dir"]) / "root.key"
        backup = alice_backup(t)
        words = words_of(t, root)
        section(app)

        # Restore: another identity's backup (an error, nothing changed), SLOW seconds late.
        open_restore(app, backup)
        w = restore_window(app)
        app.fill("restore-words", " ".join(words))
        app.click("restore-ok")
        app.frame()
        if not busy_sign(app, "restore-busy"):
            problems.append("Restore: no busy sign while it works")
        t.shoot("restore-busy", app=app, window="restore", views=ONE[:1])
        restore_open = busy_checks(app, w, "restore-cancel", problems, "Restore")
        if restore_open:
            app.wait("the restore's outcome", f"const w = {w}; return !w.busy && (w.error !== '' || !!w.report);", SLOW + 60)
            err, rep = app.js(f"const w = {w}; return [w.error, w.report];")
            need(app.js(f"return {w}.visible;"), "Restore: the window closed")
            need(err != "" and not rep, f"Restore: another identity's backup gave {err!r}, {rep!r}")
            need(app.js("const e = d.find('restore-error'); return !!e && d.shown(e);") or err in app.texts(),
                 "Restore: the error is not shown")
            need(app.js("return d.find('restore-cancel').enabled;"), "Restore: Cancel stays off after the outcome")
            need(not busy_sign(app, "restore-busy"), "Restore: the busy sign stays after the outcome")
            app.js(f"{w}.close(); return true;")
            app.wait("the restore window closed", f"return !{w}.visible;", 10)
        else:
            time.sleep(SLOW + 2)

        # Revoke: a device that does not exist (an error), SLOW seconds late.
        rw = "d.shell().settings.revoke"
        app.js(f"{rw}.openFor({{ key: 'not-a-device' }}, 'Hunt'); return true;")
        app.wait("the revoke window", f"return {rw}.visible && !!d.find('revoke-ok');", 10)
        app.fill("revoke-file", str(root))
        need(not app.js(f"return {rw}.locked;"), "bob's root key file has a passphrase")
        app.click("revoke-ok")
        app.frame()
        if not busy_sign(app, "revoke-busy"):
            problems.append("Revoke: no busy sign while it works")
        t.shoot("revoke-busy", app=app, window="revoke", views=ONE[:1])
        revoke_open = busy_checks(app, rw, "revoke-cancel", problems, "Revoke")
        if revoke_open:
            app.wait("the revoke's outcome", f"return !{rw}.busy;", SLOW + 60)
            err = app.js(f"return {rw}.error;")
            need(app.js(f"return {rw}.visible;"), "Revoke: the window closed")
            need(err != "", "Revoke of a device that does not exist: no error")
            need(app.js("const e = d.find('revoke-error'); return !!e && d.shown(e);"), "Revoke: the error is not shown")
            need(app.js("return d.find('revoke-cancel').enabled;"), "Revoke: Cancel stays off after the outcome")
            need(not busy_sign(app, "revoke-busy"), "Revoke: the busy sign stays after the outcome")
            app.js(f"{rw}.close(); return true;")
        else:
            time.sleep(SLOW + 2)
        need(not problems, "; ".join(problems))
    finally:
        t.close(app)
    return (f"Restore and Revoke ({SLOW} s each): a busy sign, Cancel off and closing refused while they work; their "
            f"errors shown, the sign gone")


# ---------------------------------------------------------------------------------------------------------------
# APPS-18: a late answer for the previous queue


def check_hunt_18(t):
    app = t.app
    following(t, "carol")
    ready(t, "long")
    net_id, _, net_rows = release_rows(t, "Long Crossing")
    _, _, held_rows = release_rows(t, "Morning Static")
    need(all(r.get("held") for r in held_rows), "Morning Static: held by bob")
    held = {r["pcm_id"] for r in held_rows}
    secs = max(float(r.get("seconds") or 0) for r in held_rows)
    t.api("/api/preview/stop", {})
    problems = []
    try:
        # A peer's release, then at once one held here: its preview's answer comes after.
        app.js(f"Player.play({json.dumps(net_rows)}, 0); Player.play({json.dumps(held_rows)}, 0); return true;")
        app.idle()
        time.sleep(1.5)
        seen = []
        end = time.time() + 1.5
        while time.time() < end:
            seen.append(app.js("return [Player.audio.duration, Player.audio.state, Player.current ? Player.current.pcm_id : ''];"))
            time.sleep(0.1)
        if any(s[0] > secs + 5 for s in seen) or seen[-1][1] != "playing" or seen[-1][2] not in held:
            problems.append(f"play: the engine plays something else than Morning Static ({secs:.0f} s tracks): "
                            f"duration, state {sorted({(round(s[0]), s[1]) for s in seen})}")
        stop_player(t, app)

        # A peer's release asked for, then one held here played at once: the release's answer comes after.
        app.js(f"Player.playRelease({js_str(net_id)}, ''); Player.play({json.dumps(held_rows)}, 0); return true;")
        app.idle()
        time.sleep(1)
        cur = app.js("return [Player.current ? Player.current.pcm_id : '', Player.current ? Player.current.title : '', Player.queue.length];")
        if cur[0] not in held:
            problems.append(f"playRelease: the queue became the earlier release's ({cur[1]!r}, {cur[2]} tracks)")
        need(not problems, "; ".join(problems))
    finally:
        stop_player(t, app)
    return "late answers for Long Crossing dropped: Morning Static plays (play, then playRelease)"


# ---------------------------------------------------------------------------------------------------------------
# APPS-26: Try again on the loading screen


BOOT_ERROR = "The node answered 500 (a test)."


def check_hunt_26(t):
    app = t.open(t.bob["data_dir"], "hunt-boot")
    try:
        t.connected(app, 60)
        # What a failed `/api/status` or `/api/identities` leaves (App.boot's error callbacks): no node error can be
        # had on demand.
        app.js(f"App.ready = false; App.bootError = {js_str(BOOT_ERROR)}; return true;")
        app.wait("the loading screen's error", f"const x = d.byText({js_str(BOOT_ERROR)}); return !!x && d.shown(x);", 10)
        need(app.js("const b = d.find('boot-retry'); return !!b && d.shown(b) && b.text === 'Try again';"),
             "no Try again on the loading screen's error")
        app.click("boot-retry")
        t.connected(app, 30)
        need(app.js("return App.bootError;") == "", "the error stays after loading again")
        t.guard(app)
    finally:
        t.close(app)
    return "the loading screen's error shows Try again; it loads the node again (the Library is back)"


# ---------------------------------------------------------------------------------------------------------------
# APPS-30: Download again after a partly failed download


def check_hunt_30(t):
    app = t.app
    following(t, "alice")
    ms, tides = ready(t, "morning_bob"), ready(t, "tides")
    _, _, ms_rows = release_rows(t, "Morning Static")
    _, _, tides_rows = release_rows(t, "Collected Tides")
    need(ms_rows[0].get("held") and not tides_rows[0].get("held"), "Morning Static held, Collected Tides not")
    rows = [ms_rows[0], tides_rows[0]]
    keep = t.api("/api/settings")["settings"]["download_keep_free"]
    w = "d.shell().download"
    before = {j.get("id") for j in jobs(t)}

    def new_jobs():
        return [j for j in jobs(t) if j.get("id") not in before]

    # Saved on a quiet file system (the session's tmpfs), whose free space stays put while the check runs.
    out = Path(os.environ.get("XDG_RUNTIME_DIR") or "/dev/shm") / f"szn-hunt30-{os.getpid()}"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    try:
        # Collected Tides is refused for space; Morning Static (held: rebuilt here) starts. Over the setting, a track
        # held needs 1 GiB and its size (what the rebuild writes, NODES-11), one fetched 1 GiB and 2 × its estimate
        # (NODES-5): the setting leaves the room halfway between the two.
        held, fetched = ms_rows[0]["size"], 2 * tides_rows[0]["size"]
        need(0 < held < fetched, f"Morning Static's track {held} bytes, 2 × Collected Tides' {fetched}")
        app.js(f"d.closePopups(); Nav.reset(); Nav.downloadTracks({json.dumps(rows)}); return true;")
        window(app)
        app.fill("download-to", str(out))
        st = os.statvfs(out)
        free = st.f_bavail * st.f_frsize
        need(free > (1 << 30) + (64 << 20), f"{out}: {free} bytes free")
        t.api("/api/settings", {"download_keep_free": free - (1 << 30) - (held + fetched) // 2})
        app.click("download-ok")
        app.wait("the first answers", f"const w = {w}; return !w.busy && w.error !== '';", 60)
        first = new_jobs()
        err = app.js(f"return {w}.error;")
        need([j["version"] for j in first] == [ms["version"]], f"the first Download: jobs {[(j.get('title'), j['version']) for j in first]}, {err!r}")
        need("Collected Tides" in err and "free space" in err, f"the first Download's error: {err!r}")
        t.api("/api/settings", {"download_keep_free": keep})
        app.click("download-ok")
        app.wait("the window closed", f"return !{w}.visible;", 60)
        got = wait_api("Collected Tides started", lambda: (n := new_jobs()) and any(j["version"] == tides["version"] for j in n) and n, 30)
        time.sleep(1)
        got = new_jobs()
        per = {v: sum(1 for j in got if j["version"] == v) for v in (ms["version"], tides["version"])}
        need(per[ms["version"]] == 1, f"Morning Static started {per[ms['version']]} times")
        need(per[tides["version"]] == 1, f"Collected Tides started {per[tides['version']]} times")
    finally:
        t.api("/api/settings", {"download_keep_free": keep})
        app.js(f"if ({w}.visible) {w}.close(); return true;")
        try:
            wait_api("the downloads ended", lambda: all(j["state"] in ("done", "failed", "cancelled") for j in new_jobs()), 120, 1)
        finally:
            shutil.rmtree(out, ignore_errors=True)
    return "Download again after Collected Tides was refused: only Collected Tides starts (Morning Static once)"


# ---------------------------------------------------------------------------------------------------------------
# APPS-33: a tag typed just before the review window closes


LATE_TITLE = "Typed Before Closing"


def check_hunt_33(t):
    app = t.app
    if "rip" not in review.S:
        review.check_review_rip(t)
    iid = review.S["rip"]["iid"]
    review.reopen(app, iid, 2)
    first = sorted(f["path"] for f in t.api(f"/api/import/{iid}/tags")["files"])[0]
    review.select_file(app, "tagsTable", first)
    shown = review.tag_rows(app)
    i = next(k for k, x in enumerate(shown) if x[0].upper() == "TITLE")
    app.fill("review-tag-value", LATE_TITLE, index=i)
    app.js("d.shell().review.close(); return true;")
    try:
        wait_api("the TITLE on the node", lambda: review.value_of(review.node_tags(t, iid, first), "TITLE") == [LATE_TITLE], 10)
    except Fail:
        raise Fail(f"TITLE typed before closing is lost: the node has {review.value_of(review.node_tags(t, iid, first), 'TITLE')}")
    return f"{first}: TITLE typed and the window closed at once; the node has it"
