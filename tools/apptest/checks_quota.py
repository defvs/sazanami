"""Check of the feed quota warnings and the Double the limit buttons on the Following and key pages."""

import json
import random
import time
import zlib
from pathlib import Path

from driver import Fail, need


def noise_png(w, h, seed):
    """A PNG of noise (it does not compress)."""
    rng = random.Random(seed)
    raw = b"".join(b"\x00" + rng.randbytes(w * 3) for _ in range(h))

    def chunk(kind, data):
        return len(data).to_bytes(4, "big") + kind + data + zlib.crc32(kind + data).to_bytes(4, "big")

    ihdr = w.to_bytes(4, "big") + h.to_bytes(4, "big") + bytes([8, 2, 0, 0, 0])
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def quota_text(q):
    """What the app shows of a quota (App.quotaText)."""
    def size(n):
        units, x, k = ["B", "KB", "MB", "GB", "TB"], n, 0
        while x >= 1000 and k < len(units) - 1:
            x /= 1000
            k += 1
        return f"{n} B" if k == 0 else f"{x:.{1 if x < 10 else 0}f} {units[k]}".replace(".0 ", " ")

    if q["measure"] == "entries":
        return f"{q['used']:,} of {q['of']:,} entries"
    if q["measure"] == "per_day":
        return f"{q['used']:,} of {q['of']:,} entries in one day"
    return f"{size(q['used'])} of {size(q['of'])}"


def wait_until(what, fn, timeout=30, every=0.25):
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(every)
    raise Fail(f"timed out waiting for {what}")


def warnings(app):
    """The quota warnings shown: [key, badge, text]."""
    return app.js("""
        return d.findAll('quota-warning').map((w) => [w.author.key, d.within(w, 'quota-badge').text,
            d.within(w, 'quota-text').text]);""")


def double(app, key):
    ok = app.js(f"""
        const w = d.findAll('quota-warning').find((w) => w.author.key === {json.dumps(key)});
        if (!w) return false;
        d.click(d.within(w, 'quota-double'));
        return true;""")
    need(ok, f"no Double the limit for {key[:16]}")


def check_quota(t):
    """alice (followed) over a limit of half her small blobs, dave (trusted through carol) near a limit his blobs fill
    to 90 % (after he sets a 236 KB avatar): the warnings with what is used and the limit, and the Double the limit
    buttons, on Following and on dave's page; each button doubles the limit; then the defaults."""
    app, st = t.app, t.st
    alice, dave = st["nodes"]["alice"], st["nodes"]["dave"]
    avatar = t.scratch / "quota-avatar.png"
    avatar.write_bytes(noise_png(280, 280, 77))
    type(t.api)(dave)("/api/profile", {"avatar": str(avatar)})

    def quota_of(key):
        f = t.api("/api/follows")
        return next((a.get("quota") for a in f["following"] + f["trusted"] if a["key"] == key), None)

    def synced():
        t.api("/api/sync", {})
        qa, qd = quota_of(alice["key"]), quota_of(dave["key"])
        return qa and qa["blob_bytes"] > 1 and qd and qd["blob_bytes"] > Path(avatar).stat().st_size and (qa, qd)

    qa, qd = wait_until("alice's blobs and dave's new profile on bob", synced, 90, 1)
    lim = max(-(-qd["blob_bytes"] * 10 // 9), 50_000 * qd["busiest_day"] + 1)
    need(qd["blob_bytes"] * 5 >= lim * 4, f"dave's small blobs ({qd['blob_bytes']} bytes) cannot be near a limit")
    t.api("/api/limit", {"key": dave["key"], "limit": lim})
    t.api("/api/limit", {"key": alice["key"], "limit": qa["blob_bytes"] // 2})
    qa, qd = quota_of(alice["key"]), quota_of(dave["key"])
    need(qa["level"] == "over" and qd["level"] == "near" and qd["measure"] == "blob_bytes", f"levels {qa} {qd}")

    app.go("/following", "return d.findAll('quota-warning').length === 2;")
    shown = {k: (b, x) for k, b, x in warnings(app)}
    need(shown.get(alice["key"]) == ("over quota", quota_text(qa)), f"alice's warning {shown.get(alice['key'])}")
    need(shown.get(dave["key"]) == ("near quota", quota_text(qd)), f"dave's warning {shown.get(dave['key'])}")
    need(app.js(f"""const w = d.findAll('quota-warning').find((w) => w.author.key === {json.dumps(dave['key'])});
        for (let p = w; p; p = p.parent) if (p.objectName === 'trusted-row') return true; return false;"""),
         "dave's warning is not in his Trusted row")
    t.guard()
    t.shoot("following-quota")
    before = qa["limit"]
    double(app, alice["key"])
    wait_until("alice's limit doubled", lambda: quota_of(alice["key"])["limit"] == 2 * before, 10)
    qa = quota_of(alice["key"])
    app.wait("the page with alice's new limit", f"""const w = d.findAll('quota-warning')
        .find((w) => w.author.key === {json.dumps(alice['key'])});
        return w && d.within(w, 'quota-text').text === {json.dumps(quota_text(qa))};""", 10)

    app.go(f"/key/{dave['key']}", "return d.findAll('quota-warning').length === 1;")
    need(warnings(app) == [[dave["key"], "near quota", quota_text(qd)]], f"dave's page: {warnings(app)}")
    t.guard()
    t.shoot("key-quota", views=[("light", (1440, 900)), ("dark", (800, 600))])
    double(app, dave["key"])
    wait_until("dave's limit doubled", lambda: quota_of(dave["key"])["limit"] == 2 * lim, 10)
    app.wait("dave's warning gone", "return d.findAll('quota-warning').length === 0;", 10)
    for k in (alice["key"], dave["key"]):
        t.api("/api/limit", {"key": k, "limit": "default"})
    app.go("/following", "return d.findAll('followed').length > 0;")
    need(not warnings(app), f"a warning after the defaults: {warnings(app)}")
    need(not any(q["custom"] for q in (quota_of(alice["key"]), quota_of(dave["key"]))), "limits not back")
    return (f"quota: alice over ({quota_text(qa)} after Double the limit), dave near ({quota_text(qd)}), each "
            f"button doubled the limit (checked in /api/follows); defaults back, no warning")
