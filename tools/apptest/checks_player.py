"""Checks of the player: a release held here plays (on the null sink, SZN_AUDIO_OUTPUT=none), says so, pauses,
moves on and back, seeks; a release on the network is fetched first (`POST /api/preview`), shows Buffering, then
plays."""

import time
import urllib.parse

from driver import need

ORDER = 40
STEPS = ["play_held", "play_network"]


def state(app):
    return app.js("return {state: Player.state, index: Player.index, pos: Player.position, dur: Player.duration, "
                  "error: Player.error, out: Player.hasOutput, title: Player.current ? Player.current.title : ''};")


def playing(app, what, timeout=60):
    app.wait(what, "return Player.state === 'playing' && Player.position > 0;", timeout)


def own_release(t):
    rows = t.api("/api/browse?" + urllib.parse.urlencode({"kind": "releases", "q": "Morning Static", "limit": 5}))["items"]
    need(rows, "bob's Morning Static not found")
    return rows[0]


def check_play_held(t):
    app = t.app
    need(app.js("return Player.audio !== null;"), "no Audio engine in this build")
    rel = own_release(t)
    app.open("release", rel["id"], "const p = d.find('release-page'); return !!p && !!p.r;")
    app.click("release-play")
    playing(app, "playing", 30)
    s = state(app)
    need(app.js("return d.find('player-title').text;") == s["title"], "the player's title")
    # apptest runs the app with SZN_AUDIO_OUTPUT=none: the null sink, shown plainly after a second.
    need(not s["out"], f"a device with SZN_AUDIO_OUTPUT=none: {s}")
    app.wait("no output shown", "return Player.noOutput && d.find('player-no-output').visible;", 5)
    need("No sound output" in app.texts(), "the words No sound output")
    out = "the null sink (No sound output shown)"
    p0 = s["pos"]
    time.sleep(1.5)
    p1 = state(app)["pos"]
    need(p1 > p0 + 0.5, f"the position does not move: {p0} → {p1}")
    t.shoot("player-playing", views=[("light", (1440, 900)), ("dark", (800, 600))])
    app.click("player-play")
    app.wait("paused", "return Player.state === 'paused';")
    a = state(app)["pos"]
    time.sleep(0.8)
    need(abs(state(app)["pos"] - a) < 0.05, "the position moves while paused")
    app.click("player-play")
    playing(app, "playing again")
    n = app.js("return Player.queue.length;")
    if n > 1:
        app.click("player-next")
        app.wait("the next track", "return Player.index === 1 && Player.state === 'playing';", 30)
        app.click("player-previous")
        app.wait("back to the first", "return Player.index === 0;", 30)
        playing(app, "playing the first")
    dur = state(app)["dur"]
    if dur > 4:
        app.js(f"Player.seek({dur / 2}); return true;")
        app.wait("seeked", f"return Player.position >= {dur / 2 - 0.5};", 10)
    app.js("Player.stop(); return true;")
    app.wait("stopped", "return !Player.active && Player.state === 'stopped';", 10)
    return f"{rel['title']}: plays on {out}, position moves, Pause/Play, Next/Previous over {n} tracks, seek; stopped"


def check_play_network(t):
    app = t.app
    rows = t.api("/api/browse?" + urllib.parse.urlencode({"kind": "releases", "q": "Collected Tides", "limit": 5}))["items"]
    net = [r for r in rows if r["class"] == "net"]
    need(net, f"Collected Tides is not on the network for bob: {[(r['title'], r['class']) for r in rows]}")
    rel = net[0]
    app.open("release", rel["id"], "const p = d.find('release-page'); return !!p && !!p.r;")
    app.click("release-play")
    app.wait("buffering", "return Player.buffering || Player.state === 'playing';", 30)
    was = app.js("return Player.buffering;")
    if was:
        need(app.has(name="player-buffering") and "Buffering" in app.texts(), "Buffering not shown")
        t.shoot("player-buffering", views=[("light", (1440, 900))])
    playing(app, "playing from the network", 120)
    s = state(app)
    tid = app.js("return Player.current.pcm_id;")
    st = t.api(f"/api/play/{tid}/state")
    need(st["state"] in ("arriving", "held"), f"the track's state on the node: {st}")
    app.js("Player.stop(); return true;")
    app.wait("stopped", "return !Player.active;", 10)
    return f"{rel['title']} (network): {'Buffering, then ' if was else ''}playing ({s['title']}; node: {st['state']})"
