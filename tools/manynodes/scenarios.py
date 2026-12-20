"""The scenarios of manynodes (mn.py scenario NAME). Each returns a dict of numbers that goes into the results file."""

import json
import random
import sqlite3
import time
from pathlib import Path

import mn
from mn import ALBUM_NODES, BLOCKS, FOLLOWS, TRUSTS, Fail, log, need, nodes, par, wait_for

# ---------------------------------------------------------------------------------------------------------------
# Helpers


def by_name():
    return {n.name: n for n in nodes()}


def expected_feeds(name):
    """The authors (node names) whose feeds `name` replicates, from the follow graph (SPEC §6)."""
    followed = {name} | set(FOLLOWS.get(name, []))
    blocked = set()
    for f in followed:
        blocked |= set(BLOCKS.get(f, []))
    blocked -= followed
    trusted = set(followed)
    for f in followed:
        trusted |= set(TRUSTS.get(f, []))
    return trusted - blocked


def records_of(n):
    """name -> [entry ids] of the release records the node signed (album and samples)."""
    return [r["entry"] for r in (n.state.get("records") or {}).values()]


def blackholes(n):
    """Blackhole routes left in a node's network namespace."""
    p = n.net_exec("ip", "route", check=False)
    return 0 if p is None else p.stdout.decode().count("blackhole")


def received_at(n, entries):
    """entry id (hex) -> (signed, received) in seconds since the epoch, for the entries the node's store holds, read
    straight from its database (read-only: a quick look, the daemon keeps writing)."""
    import sqlite3

    out = {}
    try:
        db = sqlite3.connect(f"file:{n.dir / 'store.sqlite'}?mode=ro", uri=True, timeout=10)
        for e in entries:
            r = db.execute("SELECT ts, received FROM entries WHERE id = ?", (bytes.fromhex(e),)).fetchone()
            if r is not None:
                out[e] = (r[0] / 1000, r[1] / 1000)
        db.close()
    except sqlite3.Error:
        pass
    return out


def holds(n, entry):
    """Whether node n holds the entry (szn entry): True/False/None (node down)."""
    p = n.szn_raw("entry", entry, timeout=60)
    if p.returncode == 0:
        try:
            v = json.loads(p.stdout.decode())
        except json.JSONDecodeError:
            return True
        return v.get("status") == "valid"
    err = p.stderr.decode(errors="replace")
    if "unknown entry" in err.lower():
        return False
    return None if "daemon" in err.lower() or "connect" in err.lower() else False


def status_of(n, entry):
    try:
        v = n.szn("show", entry, timeout=60)
    except Fail:
        return None
    rec = (v.get("records") or {}).get(entry)
    return rec.get("status") if rec else None


def downloads(n):
    v = n.szn("downloads", timeout=60, check=False) or {}
    return v.get("downloads") or []


def job(n, jid):
    for d in downloads(n):
        if d["id"] == jid:
            return d
    return None


def api(n, method, path, body=None, timeout=60):
    """A call of the node's local API from inside its container (address from api.json, token from api.token)."""
    script = (
        "set -e; ADDR=$(sed -E 's/.*\"addr\": *\"([^\"]+)\".*/\\1/' /data/api.json); TOK=$(cat /data/api.token); "
        f"curl -s -m {timeout} -X {method} -H \"Authorization: Bearer $TOK\" -H 'Content-Type: application/json' "
        + (f"--data-binary @- " if body is not None else "")
        + f"\"http://$ADDR{path}\""
    )
    p = n.exec("sh", "-c", script, timeout=timeout + 10, check=False,
               stdin=json.dumps(body) if body is not None else None)
    out = p.stdout.decode(errors="replace")
    try:
        return json.loads(out) if out.strip() else None
    except json.JSONDecodeError:
        return {"raw": out[:500], "stderr": p.stderr.decode(errors="replace")[:300]}


def log_errors(n, since=0):
    """ERROR/WARN/panic lines of the daemon log after byte offset `since`."""
    f = n.dir / "daemon.log"
    if not f.exists():
        return [], 0
    with open(f, "rb") as fh:
        fh.seek(since)
        data = fh.read().decode(errors="replace")
        end = fh.tell()
    bad = [ln for ln in data.splitlines() if " ERROR " in ln or "panicked" in ln or " WARN " in ln]
    return bad, end


def log_size(n):
    f = n.dir / "daemon.log"
    return f.stat().st_size if f.exists() else 0


def all_running(ns):
    return all(n.running() for n in ns)


def restart_all_down(ns):
    for n in ns:
        if n.cstate() == "paused":
            n.unpause()
        if not n.running():
            n.launch()
    for n in ns:
        n.wait_ready()


def net_of(n):
    st = n.szn("status", timeout=60, check=False) or {}
    return st.get("net") or {}


# ---------------------------------------------------------------------------------------------------------------
# 1. Bring-up


def s_bringup(args):
    """Restarts every node at once (they keep their identity and peer cache) and measures: seconds to API ready,
    to the first connection, to a routing table holding most nodes, and to fully connected sync of the graph."""
    ns = nodes()
    for n in ns:
        n.stop(timeout=60)
    # forget the peer cache so the start is a bootstrap start
    for n in ns:
        db = n.dir / "net" / "net.sqlite"
        if db.exists():
            c = sqlite3.connect(db)
            try:
                c.execute("DELETE FROM peer_cache")
                c.commit()
            except sqlite3.Error as e:
                log(f"{n.name}: {e}")
            c.close()
    t0 = time.time()
    par(lambda n: n.launch(), ns)
    ready = par(lambda n: n.wait_ready(), ns)
    t_ready = {n.name: (round(v, 1) if not isinstance(v, Exception) else str(v)) for n, v in ready.items()}
    log(f"ready: {t_ready}")

    def connected(n):
        def c():
            net = net_of(n)
            return net if (net.get("connected") or 0) > 0 else None

        _, took = wait_for(f"{n.name} connected", c, 300, every=1)
        return round(time.time() - t0, 1)

    t_conn = par(connected, ns)

    def routing(n, want):
        def c():
            net = net_of(n)
            return net if (net.get("routing_peers") or 0) >= want else None

        wait_for(f"{n.name} routing >= {want}", c, 600, every=2)
        return round(time.time() - t0, 1)

    want = len(ns) // 2
    t_route = par(lambda n: routing(n, want), ns)
    nets = {n.name: net_of(n) for n in ns}
    out = {
        "nodes": len(ns),
        "ready_s": t_ready,
        "first_connection_s": {n.name: v if not isinstance(v, Exception) else str(v) for n, v in t_conn.items()},
        f"routing_ge_{want}_s": {n.name: v if not isinstance(v, Exception) else str(v) for n, v in t_route.items()},
        "connected_now": {k: v.get("connected") for k, v in nets.items()},
        "routing_now": {k: v.get("routing_peers") for k, v in nets.items()},
        "reach": {k: (v.get("reach") or {}).get("reachability") for k, v in nets.items()},
        "kad_mode": {k: (v.get("reach") or {}).get("kad_mode") or v.get("kad_mode") for k, v in nets.items()},
    }
    fails = [n.name for n, v in list(t_conn.items()) + list(t_route.items()) if isinstance(v, Exception)]
    out["ok"] = not fails
    out["failed_nodes"] = fails
    return out


# ---------------------------------------------------------------------------------------------------------------
# 2. Sync


def feed_matrix(ns, owners):
    """For each node: which owners' records it holds, vs the expected set."""
    res = {}

    def one(n):
        exp = expected_feeds(n.name)
        got, missing, extra = [], [], []
        for o in owners:
            ents = records_of(o)
            if not ents:
                continue
            h = all(holds(n, e) for e in ents)
            if h:
                got.append(o.name)
            if o.name in exp and not h:
                missing.append(o.name)
            if o.name not in exp and h:
                extra.append(o.name)
        return {"missing": missing, "extra": extra}

    r = par(one, ns)
    for n, v in r.items():
        res[n.name] = v if not isinstance(v, Exception) else {"error": str(v)}
    return res


def s_sync(args):
    """Feeds spread along the follow graph (follows, trust one level, blocks); unfollow drops a feed; a stopped node
    catches up; a feed reaches a new follower through other holders while its author is offline."""
    B = by_name()
    ns = list(B.values())
    owners = [n for n in ns if records_of(n)]
    out = {}
    # (a) convergence of the whole graph
    t = time.time()

    def converged():
        m = feed_matrix(ns, owners)
        bad = {k: v for k, v in m.items() if v.get("missing") or v.get("error")}
        return m if not bad else None

    last = {}

    def poll():
        nonlocal last
        m = feed_matrix(ns, owners)
        last = m
        bad = {k: v for k, v in m.items() if v.get("missing") or v.get("error")}
        return m if not bad else None

    try:
        m, took = wait_for("the graph to converge", poll, 900, every=5)
        out["converge_s"] = round(took, 1)
    except Fail as e:
        out["converge_s"] = None
        out["converge_error"] = str(e)
        m = last
    out["matrix_missing"] = {k: v["missing"] for k, v in m.items() if v.get("missing")}
    out["matrix_extra"] = {k: v["extra"] for k, v in m.items() if v.get("extra")}
    log(f"sync (a): converge {out['converge_s']} s; missing {out['matrix_missing']}; extra {out['matrix_extra']}")
    runs = []
    for i in range(args.runs):
        runs.append(sync_bcd(B, i))
        log(f"sync run {i + 1}: {runs[-1]}")
    out["runs"] = runs
    for k in ("unfollow_drop_s", "refollow_back_s", "catch_up_s", "relay_feed_s"):
        vals = [r.get(k) for r in runs]
        out[k] = vals
        out[k[:-2] + "_ok"] = f"{sum(v is not None for v in vals)} of {len(vals)}"
    out["ok"] = (out.get("converge_s") is not None and not out["matrix_extra"]
                 and all(r.get(k) is not None for r in runs
                         for k in ("unfollow_drop_s", "refollow_back_s", "catch_up_s", "relay_feed_s")))
    return out


def sync_bcd(B, i):
    out = {}
    # (b) unfollow: n16 unfollows n05 -> n05's album goes from n16 (n16 has not downloaded it)
    n16, n05 = B["n16"], B["n05"]
    e05 = records_of(n05)[0]
    before = holds(n16, e05)
    n16.szn("unfollow", n05.key)
    try:
        _, took = wait_for("n16 to drop n05's record", lambda: holds(n16, e05) is False, 120, every=2)
        out["unfollow_drop_s"] = round(took, 1)
    except Fail as e:
        out["unfollow_drop_s"] = None
        out["unfollow_error"] = str(e)
    n16.szn("follow", n05.key)
    try:
        _, took = wait_for("n16 to get n05's record back", lambda: holds(n16, e05), 300, every=3,
                           on_retry=n16.sync)
        out["refollow_back_s"] = round(took, 1)
    except Fail as e:
        out["refollow_back_s"] = None
        out["refollow_error"] = str(e)
    out["unfollow_held_before"] = before
    log(f"sync (b): unfollow drop {out.get('unfollow_drop_s')} s, back {out.get('refollow_back_s')} s")

    # (c) a stopped node catches up: n15 (follows n04, trusts through n04 -> n08) stopped; n04 and n08 publish notes
    n15, n04, n08 = B["n15"], B["n04"], B["n08"]
    n15.stop()
    a04 = records_of(n04)[0]
    a08 = records_of(n08)[0]
    note4 = n04.szn("note", a04, "comment", "--text", f"while n15 was away {time.time():.0f}")["entry"]
    note8 = n08.szn("note", a08, "comment", "--text", f"n08 too {time.time():.0f}")["entry"]
    t = time.time()
    n15.start()
    try:
        _, took = wait_for("n15 to catch up", lambda: holds(n15, note4) and holds(n15, note8), 300, every=2)
        out["catch_up_s"] = round(time.time() - t, 1)
    except Fail as e:
        out["catch_up_s"] = None
        out["catch_up_error"] = str(e)
        out["catch_up_state"] = {"note4": holds(n15, note4), "note8": holds(n15, note8)}
    log(f"sync (c): catch-up {out.get('catch_up_s')} s")

    # (d) a feed through other holders: n07 offline; n02 (follows nobody) follows n07; n06 and n09 hold n07's feed
    n02, n07 = B[["n02", "n01", "n13", "n14"][i % 4]], B["n07"]
    e07 = records_of(n07)[0]
    n07.stop()
    t = time.time()
    n02.szn("follow", n07.key)
    try:
        _, took = wait_for(f"{n02.name} to get n07's feed from others", lambda: holds(n02, e07), 300, every=3,
                           on_retry=n02.sync)
        out["relay_feed_s"] = round(took, 1)
    except Fail as e:
        out["relay_feed_s"] = None
        out["relay_feed_error"] = str(e)
    n07.start()
    n02.szn("unfollow", n07.key)
    out["relay_feed_follower"] = n02.name
    log(f"sync (d): feed of an offline author {out.get('relay_feed_s')} s")
    return out


# ---------------------------------------------------------------------------------------------------------------
# 4. Downloads


def rec(n, key="album"):
    return (n.state.get("records") or {}).get(key)


def wait_record(n, entry, timeout=300):
    wait_for(f"{n.name} to hold {entry[:12]}", lambda: holds(n, entry), timeout, every=3, on_retry=n.sync)


def start_get(n, version, *flags):
    v = n.szn("get", version, *flags, timeout=300)
    return v["id"]


def wait_job(n, jid, timeout=1800, every=2.0, stall=None):
    """Waits until the job ends; returns (job, seconds). `stall`: seconds without progress that count as stuck."""
    t = time.time()
    last_done, last_change = -1, time.time()
    while True:
        d = job(n, jid) if n.running() else None
        if d:
            if d["state"] in ("done", "failed", "cancelled"):
                return d, time.time() - t
            done = d.get("pieces_done", 0)
            if done != last_done:
                last_done, last_change = done, time.time()
            elif stall and time.time() - last_change > stall:
                d["stuck"] = True
                return d, time.time() - t
        if time.time() - t > timeout:
            return dict(d or {}, timed_out=True), time.time() - t
        time.sleep(every)


def wait_progress(n, jid, frac, timeout=600):
    def c():
        d = job(n, jid)
        if not d:
            return None
        if d["state"] != "running":
            return d
        tot = d.get("pieces_total") or 0
        return d if tot and d.get("pieces_done", 0) >= frac * tot else None

    d, _ = wait_for(f"{n.name} job {jid} at {frac:.0%}", c, timeout, every=0.3)
    return d


def src_names(d):
    peers = {n.peer_id: n.name for n in nodes()}
    out = {}
    for s in d.get("sources") or []:
        if s.get("pieces", 0) > 0:
            out[peers.get(s["peer"], s["peer"][-8:])] = s["pieces"]
    return out


def remove_output(n, d):
    """Deletes a finished download's output folder from the host side and rescans, so the album can be fetched again."""
    out = d.get("output")
    if not out:
        return
    host = Path(str(out).replace("/dl", str(n.tmpfs_path() if n.opts.get("tmpfs_dl_mb") else n.dl), 1))
    if host.exists() and str(host).startswith((str(mn.SCR), str(mn.DATA))):
        import shutil

        shutil.rmtree(host, ignore_errors=True)
    n.szn("library", "scan", timeout=600, check=False)


def summary(d, took):
    return {
        "state": d.get("state"), "error": d.get("error"), "seconds": round(took, 1),
        "pieces": f"{d.get('pieces_done')}/{d.get('pieces_total')}", "resumed_pieces": d.get("resumed_pieces"),
        "sources": src_names(d), "stuck": d.get("stuck", False), "timed_out": d.get("timed_out", False),
        "mb_s": round((d.get("bytes_total") or 0) / max(took, 0.1) / 1e6, 2),
    }


def s_dl(args):
    B = by_name()
    out = {}
    runs = args.runs
    # (a) one source: n05 gets n06's album (n05 follows n06)
    n05, n06 = B["n05"], B["n06"]
    r06 = rec(n06)
    wait_record(n05, r06["entry"])
    res = []
    for i in range(runs):
        jid = start_get(n05, r06["version"])
        d, took = wait_job(n05, jid, timeout=600, stall=180)
        res.append(summary(d, took))
        remove_output(n05, d)
    out["one_source"] = res
    log(f"dl (a) one source: {res}")

    # (b) swarm: n16 gets n03's album: n03 (FLAC), n13 (FLAC -0, WAV, renamed), n14 (deflated ZIP), n10 (follows n03)
    n16, n03 = B["n16"], B["n03"]
    r03 = rec(n03)
    wait_record(n16, r03["entry"])
    res = []
    for i in range(runs):
        jid = start_get(n16, r03["version"])
        d, took = wait_job(n16, jid, timeout=600, stall=180)
        res.append(summary(d, took))
        remove_output(n16, d)
    out["swarm"] = res
    log(f"dl (b) swarm: {res}")

    # (b2) many downloaders at once: 8 nodes get n03's album together (downloaders upload too); n03 rate-limited
    n03.set_config(upload_rate=1_500_000)
    n03.stop()
    n03.start()
    getters = [B[x] for x in ("n04", "n05", "n06", "n07", "n08", "n09", "n12", "n15")]
    for g in getters:
        g.szn("follow", n03.key)
    for g in getters:
        try:
            wait_record(g, r03["entry"])
        except Fail as e:
            log(f"{g.name}: {e}")
    t = time.time()
    jobs = {}
    for g in getters:
        try:
            jobs[g.name] = start_get(g, r03["version"])
        except Fail as e:
            jobs[g.name] = str(e)
    res = {}

    def w(g):
        jid = jobs[g.name]
        if not isinstance(jid, int):
            return {"error": jid}
        d, took = wait_job(g, jid, timeout=900, stall=240)
        return summary(d, took)

    rr = par(w, getters)
    for g, v in rr.items():
        res[g.name] = v if not isinstance(v, Exception) else str(v)
    out["many_at_once"] = {"seconds_all": round(time.time() - t, 1), "jobs": res}
    log(f"dl (b2) many at once: {out['many_at_once']}")
    n03.set_config(upload_rate=None)
    n03.stop()
    n03.start()
    for g in getters:
        d = job(g, jobs[g.name]) if isinstance(jobs[g.name], int) else None
        if d:
            remove_output(g, d)
        g.szn("unfollow", n03.key, check=False)  # the follow graph as it was

    # (c) the source goes away mid-download: n16 gets n05's album (only n05 has it) at 2 MB/s; n05 killed at 30 %,
    # back 40 s later
    n05.set_config(upload_rate=2_000_000)
    n05.stop()
    n05.start()
    r05 = rec(n05)
    wait_record(n16, r05["entry"])
    res = []
    for i in range(runs):
        jid = start_get(n16, r05["version"])
        try:
            wait_progress(n16, jid, 0.3)
        except Fail as e:
            res.append({"error": str(e)})
            continue
        kind = ["kill9", "stop", "pause"][i % 3]
        if kind == "kill9":
            n05.kill9()
        elif kind == "stop":
            n05.stop()
        else:
            n05.pause()
        time.sleep(40)
        if kind == "pause":
            n05.unpause()
        else:
            n05.start()
        d, took = wait_job(n16, jid, timeout=900, stall=300)
        s = summary(d, took)
        s["source_went"] = kind
        res.append(s)
        remove_output(n16, d)
    out["source_goes_away"] = res
    log(f"dl (c) source goes away: {res}")

    # (d) the downloader restarts and resumes: n10 gets n04's album (n04 at 1 MB/s); n10 killed / stopped at 40 %
    n04, n10 = B["n04"], B["n10"]
    n04.set_config(upload_rate=1_000_000)
    n04.stop()
    n04.start()
    r04 = rec(n04)
    wait_record(n10, r04["entry"])
    res = []
    for i in range(runs):
        jid = start_get(n10, r04["version"])
        try:
            d0 = wait_progress(n10, jid, 0.4)
        except Fail as e:
            res.append({"error": str(e)})
            continue
        before = d0.get("pieces_done")
        kind = "kill9" if i % 2 == 0 else "stop"
        n10.kill9() if kind == "kill9" else n10.stop()
        time.sleep(5)
        n10.start()
        d, took = wait_job(n10, jid, timeout=900, stall=300)
        s = summary(d, took)
        s.update(before_restart=before, restart=kind)
        res.append(s)
        remove_output(n10, d)
    out["downloader_restarts"] = res
    log(f"dl (d) downloader restarts: {res}")
    n04.set_config(upload_rate=None)
    n04.stop()
    n04.start()

    n05.set_config(upload_rate=None)
    n05.stop()
    n05.start()
    return out



def fill(path, leave):
    """Writes path/ballast.bin until `leave` bytes are free (the node may write at the same time: a full disk stops
    the ballast early). Returns (bytes written, free bytes after)."""
    import errno
    import os

    st = os.statvfs(path)
    left = st.f_bavail * st.f_frsize - leave
    chunk = b"\0" * (4 << 20)
    wrote = 0
    try:
        with open(path / "ballast.bin", "wb") as f:
            while left > 0:
                k = min(len(chunk), left)
                f.write(chunk[:k])
                f.flush()
                wrote += k
                left -= k
    except OSError as e:
        if e.errno != errno.ENOSPC:
            raise
    st = os.statvfs(path)
    return wrote, st.f_bavail * st.f_frsize


def unfill(path, n=None):
    """Removes the ballast and waits until the space is back (a file still open somewhere keeps it): seconds waited,
    and what still had /dl or the ballast open in the node's container when it took long."""
    import os

    (path / "ballast.bin").unlink()
    t = time.time()
    while True:
        st = os.statvfs(path)
        if st.f_bfree >= 0.9 * st.f_blocks:
            return {"seconds": round(time.time() - t, 1)}
        if time.time() - t > 60:
            held = None
            if n is not None:
                held = n.exec("sh", "-c", "for p in /proc/[0-9]*; do ls -l $p/fd 2>/dev/null | grep -E 'ballast|/dl'; "
                              "done", check=False).stdout.decode(errors="replace")[-600:]
            return {"seconds": None, "free_mb": round(st.f_bavail * st.f_frsize / 1e6, 1), "held": held}
        time.sleep(0.5)


def dstore_mb(n):
    d = n.dir / "net" / "downloads"
    return round(sum(q.stat().st_size for q in d.rglob("*") if q.is_file()) / 1e6, 1) if d.exists() else 0.0


def clear_dstore(n):
    """Empties a node's download store (stopped; started again): the pieces a failed job left cannot be freed through
    the API, and they would make the next get of the same album start complete."""
    import shutil

    n.stop()
    net = n.dir / "net"
    for q in net.glob("downloads.sqlite*"):
        q.unlink()
    shutil.rmtree(net / "downloads", ignore_errors=True)
    n.start()


def files_in(path):
    return sorted(str(q.relative_to(path)) for q in path.rglob("*") if q.is_file() and q.name != "ballast.bin")


def make_n17(tmp, mb=1400):
    """A node outside the topology (n17, .27) whose data dir and download folder are on one small tmpfs (a full disk
    for everything); its log goes to the host disk so it can be read while the tmpfs is full."""
    mn.sh(["docker", "rm", "-f", mn.PREFIX + "n17"], check=False)
    if tmp.exists() and mn.sh(["findmnt", "-n", "-o", "FSTYPE", tmp], check=False).stdout.decode().strip() == "tmpfs":
        mn.sh(["sudo", "-n", "umount", tmp])
    tmp.mkdir(parents=True, exist_ok=True)
    mn.sh(["sudo", "-n", "mount", "-t", "tmpfs", "-o", f"size={mb}m,uid={mn.UID},gid={mn.UID},mode=0755", "tmpfs",
           tmp])
    n = mn.Node.__new__(mn.Node)
    n.name, n.opts, n.idx = "n17", {"mem": 900}, 17
    n.ip, n.cname = f"{mn.SUBNET}.27", mn.PREFIX + "n17"
    n.dir, n.dl, n.music = tmp / "data", tmp / "dl", mn.SCR / "music" / "n17"
    for d in (n.dir, n.dl, n.music):
        d.mkdir(parents=True, exist_ok=True)
    n.state = {}
    logf = mn.DATA / "n17-daemon.log"
    logf.write_bytes(b"")
    n.opts["extra_mounts"] = [(str(logf), "/data/daemon.log")]
    (n.dir / "daemon.log").write_bytes(b"")  # the mount point
    mn.init_node(n)
    n.state["boot"] = mn.boot_addrs(mn.nodes())
    n.save_state()
    n.config(n.state["boot"])
    n.create()
    n.start()
    n.log_path = logf
    return n


def log_lines(path, since=0):
    with open(path, "rb") as fh:
        fh.seek(since)
        data = fh.read().decode(errors="replace")
        end = fh.tell()
    return [ln for ln in data.splitlines() if " ERROR " in ln or "panicked" in ln or " WARN " in ln], end


def s_diskfull(args):
    """The downloader's disk fills up mid-download. (e0) not enough room before the get: refused up front.
    (e1) n16's download folder (a 1400 MB tmpfs) fills at 30 % of n05's album (60.7 MiB, n05 at 2 MB/s): the pieces
    are in the data dir, the rebuild hits the full disk. (e2) n17 has one 1400 MB tmpfs for its data dir and its
    download folder: the pieces and the databases hit the full disk. Each time: the error, the daemon still up, what is
    left in the folder, and whether the album comes once room is made."""
    B = by_name()
    n05, n16 = B["n05"], B["n16"]
    runs = args.runs
    out = {}
    n05.set_config(upload_rate=2_000_000)
    n05.stop()
    n05.start()
    r05 = rec(n05)
    wait_record(n16, r05["entry"])
    tmp = n16.tmpfs_path()
    only = __import__("os").environ.get("MN_ONLY", "")

    # (e0) refused before anything is fetched
    if not only:
        wrote, free = fill(tmp, 30 << 20)
        p = n16.szn_raw("get", r05["version"], timeout=300)
        out["refused_up_front"] = {
            "exit": p.returncode, "free_mb": round(free / 1e6, 1),
            "said": (p.stderr.decode(errors="replace") or p.stdout.decode(errors="replace"))[-300:]}
        if p.returncode == 0:
            jid = json.loads(p.stdout.decode())["id"]
            d, took = wait_job(n16, jid, timeout=600, stall=240)
            out["refused_up_front"]["job"] = summary(d, took)
        out["refused_up_front"]["space_back"] = unfill(tmp, n16)
        log(f"diskfull (e0) refused up front: {out['refused_up_front']}")

    # (e1) the download folder fills mid-download
    res = []
    for i in range(0 if only else runs):
        left_mb = dstore_mb(n16)
        clear_dstore(n16)
        _, since = log_errors(n16)
        jid = start_get(n16, r05["version"])
        try:
            d0 = wait_progress(n16, jid, 0.3)
        except Fail as e:
            res.append({"error": str(e)})
            continue
        wrote, free = fill(tmp, 20 << 20)
        d, took = wait_job(n16, jid, timeout=900, stall=300)
        s = summary(d, took)
        s.update(store_mb_before=left_mb, filled_at=d0.get("state"), free_mb=round(free / 1e6, 1),
                 left_in_folder=files_in(tmp)[:12],
                 errors_in_log=[ln[:220] for ln in log_errors(n16, since)[0][-5:]],
                 status_ok=bool(n16.szn("status", check=False)))
        s["space_back"] = unfill(tmp, n16)
        if d.get("state") != "done":
            for q in sorted(tmp.iterdir()):
                if q.is_dir():
                    __import__("shutil").rmtree(q, ignore_errors=True)
            p = n16.szn_raw("get", r05["version"], timeout=300)
            if p.returncode == 0:
                d2, took2 = wait_job(n16, json.loads(p.stdout.decode())["id"], timeout=900, stall=300)
                s["after_freeing"] = summary(d2, took2)
                remove_output(n16, d2)
            else:
                s["after_freeing"] = {"refused": p.stderr.decode(errors="replace")[-300:]}
        else:
            remove_output(n16, d)
        s["store_mb_after"] = dstore_mb(n16)
        s["listed_after"] = [{k: j.get(k) for k in ("id", "download", "state", "bytes_done")}
                             for j in downloads(n16)[:4]]
        res.append(s)
        log(f"diskfull (e1) run {i + 1}: {s}")
    out["download_folder_full"] = res

    # (e2) one small disk for everything
    t17 = mn.DATA / "tmpfs" / "n17"
    clear_dstore(n16)  # the pieces its failed jobs left: n16 would serve the album at full speed
    n17 = make_n17(t17)
    res = []
    try:
        n17.szn("follow", n05.key)
        wait_record(n17, r05["entry"], timeout=300)
        for i in range(max(1, runs - 1)):
            if i:
                clear_dstore(n17)
            since = n17.log_path.stat().st_size
            jid = start_get(n17, r05["version"])
            try:
                d0 = wait_progress(n17, jid, 0.3)
            except Fail as e:
                res.append({"error": str(e)})
                continue
            wrote, free = fill(t17, 8 << 20)
            d, took = wait_job(n17, jid, timeout=600, stall=180)
            s = summary(d, took)
            s.update(filled_at=d0.get("state"), free_mb=round(free / 1e6, 1))
            # the node while the disk is full
            st = n17.szn_raw("status", timeout=60)
            s["status_exit"] = st.returncode
            nt = n17.szn_raw("note", r05["entry"], "comment", "--text", f"while full {time.time():.0f}", timeout=60)
            s["note_while_full"] = {"exit": nt.returncode, "said": nt.stderr.decode(errors="replace")[-200:]}
            s["container"] = n17.cstate()
            s["errors_in_log"] = [ln[:220] for ln in log_lines(n17.log_path, since)[0][-8:]]
            s["space_back"] = unfill(t17, n17)
            time.sleep(30)
            s["after_freeing_same_job"] = {k: v for k, v in (job(n17, jid) or {}).items()
                                           if k in ("state", "error", "pieces_done", "pieces_total", "bytes_done")}
            if not n17.running():
                n17.start()
                s["restarted"] = True
            dj = job(n17, jid) or {}
            if dj.get("state") == "done":
                remove_output(n17, dj)
            elif dj.get("state") in ("running", "paused"):
                d2, took2 = wait_job(n17, jid, timeout=600, stall=180)
                s["same_job_end"] = summary(d2, took2)
                remove_output(n17, d2)
            else:
                for q in sorted(n17.dl.iterdir()):
                    if q.is_dir():
                        __import__("shutil").rmtree(q, ignore_errors=True)
                p = n17.szn_raw("get", r05["version"], timeout=300)
                if p.returncode == 0:
                    d2, took2 = wait_job(n17, json.loads(p.stdout.decode())["id"], timeout=600, stall=180)
                    s["after_freeing"] = summary(d2, took2)
                    remove_output(n17, d2)
                else:
                    s["after_freeing"] = {"refused": p.stderr.decode(errors="replace")[-300:]}
            res.append(s)
            log(f"diskfull (e2) run {i + 1}: {s}")
        n17.kill9()
        out["one_disk_full"] = res
        out["n17_sqlite_after_kill9"] = sqlite_check(n17)
        n17.start()
        out["n17_back_after"] = bool(n17.szn("status", check=False))
        log(f"diskfull (e2) sqlite after kill -9: {out['n17_sqlite_after_kill9']}, back {out['n17_back_after']}")
    finally:
        n17.stop()
        mn.sh(["cp", n17.log_path, mn.SCR / "n17-daemon.log"], check=False)
        mn.sh(["docker", "rm", "-f", n17.cname], check=False)
        mn.sh(["sudo", "-n", "umount", t17], check=False)
    n05.set_config(upload_rate=None)
    n05.stop()
    n05.start()
    return out

# ---------------------------------------------------------------------------------------------------------------
# 5. Private groups


def group_state(n, gid):
    v = n.szn("group", "list", timeout=60, check=False) or {}
    for g in v.get("groups") or []:
        if g["id"] == gid or g["id"].startswith(gid) or gid.startswith(g["id"]):
            return g.get("state")
    return None


def leaks(n, entries):
    """Group entries a non-member holds (any status)."""
    out = []
    for e in entries:
        p = n.szn_raw("entry", e, timeout=60)
        if p.returncode == 0:
            out.append(e[:12])
    return out


def s_groups(args):
    B = by_name()
    out = {}
    founder = B["n06"]
    members = [B["n07"], B["n08"], B["n09"], B["n15"]]
    outsiders = [B["n05"], B["n10"], B["n01"], B["n04"]]  # n05 follows n06; n04 is n15's followed key
    g = founder.szn("group", "create", f"Night Choir {int(time.time()) % 10000}")
    gid = g["id"]
    out["group"] = gid
    founder.state["group"] = gid
    founder.save_state()
    joins = {}
    t = time.time()
    links = {}
    for m in members:
        links[m.name] = founder.szn("group", "invite", gid, "--name", m.name)["link"]
        m.szn("group", "join", links[m.name])
    for m in members:
        try:
            _, took = wait_for(f"{m.name} to join", lambda m=m: group_state(m, gid) == "joined", 300, every=2)
            joins[m.name] = round(time.time() - t, 1)
        except Fail as e:
            joins[m.name] = f"{e}; state {group_state(m, gid)}"
    out["join_s"] = joins
    log(f"groups: joins {joins}")
    # a group-only album at the founder
    gdir = mn.SCR / "music" / "n06" / "group-only"
    mn.synth_release(gdir / "Night Choir - Hidden Rooms", "Night Choir", "Hidden Rooms", 2, 6001, 20)
    founder.szn("library", "add", "/music/group-only", "--group", gid)
    founder.szn("library", "scan", timeout=600)
    r = mn.import_release(founder, "/music/group-only/Night Choir - Hidden Rooms", group=gid)
    grec = r["entry"]
    gver = r["version"]
    out["group_record"] = grec
    group_entries = [grec]
    t = time.time()
    seen = {}
    for m in members:
        try:
            _, took = wait_for(f"{m.name} to see the group record", lambda m=m: holds(m, grec), 300, every=2)
            seen[m.name] = round(time.time() - t, 1)
        except Fail as e:
            seen[m.name] = str(e)
    out["record_seen_s"] = seen
    log(f"groups: record seen {seen}")
    # a member downloads it (group node, group folder)
    n08 = B["n08"]
    try:
        jid = start_get(n08, gver)
        d, took = wait_job(n08, jid, timeout=600, stall=180)
        out["member_download"] = summary(d, took)
        out["member_download"]["output"] = d.get("output")
    except Fail as e:
        out["member_download"] = {"error": str(e)}
    log(f"groups: member download {out['member_download']}")
    # member offline and back
    n09 = B["n09"]
    n09.stop()
    note1 = founder.szn("note", grec, "comment", "--text", "while n09 was away", "--group", gid)["entry"]
    group_entries.append(note1)
    t = time.time()
    n09.start()
    try:
        _, took = wait_for("n09 to get the note after restart", lambda: holds(n09, note1), 300, every=2)
        out["member_back_s"] = round(time.time() - t, 1)
    except Fail as e:
        out["member_back_s"] = str(e)
    # founder offline: members still sync among themselves
    founder.stop()
    note2 = n08.szn("note", grec, "comment", "--text", "founder away", "--group", gid)["entry"]
    group_entries.append(note2)
    try:
        _, took = wait_for("n09 to get n08's note while the founder is away", lambda: holds(n09, note2), 300,
                           every=2)
        out["members_without_founder_s"] = round(took, 1)
    except Fail as e:
        out["members_without_founder_s"] = str(e)
    founder.start()
    log(f"groups: member back {out['member_back_s']}, without founder {out['members_without_founder_s']}")
    # n07 signs a note, then is removed
    n07 = B["n07"]
    note7 = n07.szn("note", grec, "comment", "--text", "n07's note", "--group", gid)["entry"]
    group_entries.append(note7)
    try:
        wait_for("n08 to get n07's note", lambda: holds(n08, note7), 300, every=2)
    except Fail as e:
        out["n07_note"] = str(e)
    founder.szn("group", "remove", gid, n07.key)
    t = time.time()
    try:
        _, took = wait_for("n07 to learn it was removed", lambda: group_state(n07, gid) == "removed", 300, every=3,
                           on_retry=lambda: n07.szn("group", "sync", gid, check=False))
        out["removed_learned_s"] = round(took, 1)
    except Fail as e:
        out["removed_learned_s"] = f"{e}; state {group_state(n07, gid)}"
    try:
        _, took = wait_for("n08 to stop showing n07's note", lambda: not holds(n08, note7), 300, every=3)
        out["removed_note_hidden_s"] = round(took, 1)
    except Fail as e:
        out["removed_note_hidden_s"] = str(e)
    # after the removal: the founder's new note does not reach n07; a note n07 signs for the group is not taken
    note_after = founder.szn("note", grec, "comment", "--text", "after n07 left", "--group", gid)["entry"]
    group_entries.append(note_after)
    p = n07.szn_raw("note", grec, "comment", "--text", "n07 after removal", "--group", gid, timeout=60)
    n07_after = json.loads(p.stdout.decode())["entry"] if p.returncode == 0 else None
    out["removed_can_sign"] = {"exit": p.returncode, "said": p.stderr.decode(errors="replace")[-200:]}
    try:
        wait_for("n08 to get the founder's note after the removal", lambda: holds(n08, note_after), 300, every=3)
    except Fail as e:
        out["note_after_removal_members"] = str(e)
    time.sleep(40)
    out["removed_got_new_note"] = holds(n07, note_after)
    out["members_took_removed_note"] = (
        {m.name: entry_status(m, n07_after) for m in (founder, n08)} if n07_after else None)
    # an invite cancelled before use is refused
    link_c = founder.szn("group", "invite", gid, "--name", "cancelled")["link"]
    inv = founder.szn("group", "show", gid, check=False) or {}
    open_inv = [i for i in inv.get("invites") or [] if i.get("name") == "cancelled" and i.get("state") == "open"]
    if open_inv:
        founder.szn("group", "cancel", gid, open_inv[0]["id"], check=False)
    p = B["n05"].szn_raw("group", "join", link_c, timeout=60)
    time.sleep(20)
    out["cancelled_invite"] = {"found": bool(open_inv), "exit": p.returncode,
                               "said": (p.stderr.decode(errors="replace") or p.stdout.decode(errors="replace"))[-200:],
                               "state_after": group_state(B["n05"], gid)}
    # a used invite again (by an outsider) is refused
    p = B["n10"].szn_raw("group", "join", links["n07"], timeout=60)
    out["reused_invite"] = {"exit": p.returncode, "stderr": p.stderr.decode(errors="replace")[-200:],
                           "stdout": p.stdout.decode(errors="replace")[-300:]}
    time.sleep(20)
    out["reused_invite"]["state_after"] = group_state(B["n10"], gid)
    # n09 leaves
    n09.szn("group", "leave", gid)
    time.sleep(5)
    out["left_state"] = group_state(n09, gid)
    out["left_still_holds"] = leaks(n09, group_entries)
    # leaks to non-members, after all of this
    out["outsider_leaks"] = {o.name: leaks(o, group_entries) for o in outsiders}
    hits = {}
    for o in outsiders:
        v = o.szn("search", "Hidden Rooms", check=False) or []
        hits[o.name] = len(v) if isinstance(v, list) else v
    out["outsider_search_hits"] = hits
    out["group_entries"] = group_entries
    log(f"groups: {json.dumps(out)[:1500]}")
    return out


# ---------------------------------------------------------------------------------------------------------------
# 6. Backup and restore


def entry_status(n, e):
    """The status of an entry as node n stores it, or None when it does not hold it."""
    p = n.szn_raw("entry", e, timeout=60)
    if p.returncode != 0:
        return None
    try:
        return json.loads(p.stdout.decode()).get("status")
    except json.JSONDecodeError:
        return "?"


def clone_node(src, name, ip_last, data_dir):
    """Another node with src's options, its own container, address and data dir (not in the topology)."""
    n = mn.Node.__new__(mn.Node)
    n.name, n.opts, n.idx = name, dict(src.opts), ip_last - 10
    n.ip, n.cname = f"{mn.SUBNET}.{ip_last}", mn.PREFIX + name
    n.dir, n.music, n.dl = data_dir, src.music, src.dl.parent / name
    n.dl.mkdir(parents=True, exist_ok=True)
    sf = data_dir / "mn-state.json"
    n.state = json.loads(sf.read_text()) if sf.exists() else {}
    return n


def old_install_check(B, n15, old_copy, grec, gid):
    """Runs the old install (its data dir from before the backup) beside the restored node for a while: what it signs,
    public and in the group, and whether n01 (follows n15), the restored node and n08 (a group member) take it."""
    import shutil

    odir = mn.DATA / "n15old"
    shutil.rmtree(odir, ignore_errors=True)
    shutil.copytree(old_copy, odir, symlinks=True)
    o = clone_node(n15, "n15old", 40, odir)
    mn.sh(["docker", "rm", "-f", o.cname], check=False)
    o.config(o.state["boot"])
    o.create()
    res = {}
    try:
        o.start()
        e15 = records_of(n15)[0]
        note = o.szn("note", e15, "comment", "--text", f"from the old install {time.time():.0f}")["entry"]
        gnote = None
        if grec and gid:
            gnote = o.szn("note", grec, "comment", "--text", "old install, group", "--group", gid,
                          check=False)
            gnote = gnote.get("entry") if isinstance(gnote, dict) else None
        n01, n08 = B["n01"], B["n08"]
        t = time.time()
        seen = {}
        while time.time() - t < 150:
            seen = {"n01": entry_status(n01, note), "restored": entry_status(n15, note)}
            if gnote:
                seen["n08_group"] = entry_status(n08, gnote)
                seen["restored_group"] = entry_status(n15, gnote)
            if all(v is not None for v in seen.values()):
                break
            time.sleep(5)
        res["old_note_status"] = seen
        res["seconds"] = round(time.time() - t, 1)
        res["old_log_errors"] = [ln[:220] for ln in log_errors(o)[0][-8:]]
        res["old_group_state"] = o.szn("group", "list", check=False)
        if isinstance(res["old_group_state"], dict):
            res["old_group_state"] = [(g["id"][:12], g["state"], g.get("error"))
                                      for g in res["old_group_state"].get("groups", [])]
    finally:
        o.stop(timeout=30)
        mn.sh(["docker", "rm", "-f", o.cname], check=False)
        shutil.rmtree(odir, ignore_errors=True)
    return res


def s_backup(args):
    """n15 (follows n04, member of the group of s_groups) saves a backup; its data dir is wiped and the node is made
    again in a new container from its words and the backup, once without and once with --revoke-old."""
    import shutil

    B = by_name()
    n15 = B["n15"]
    out = {}
    root = n15.dir / "root.key"
    words = n15.szn("identity", "words", "/data/root.key")["words"]
    gid = B["n06"].state.get("group")
    n15.set_config(upload_slots=3, sync_interval_secs=25)
    n15.stop()
    n15.start()
    before = {
        "following": [x["key"] for x in n15.szn("following")["following"]],
        "groups": sorted((g["id"], g["state"]) for g in n15.szn("group", "list")["groups"]),
        "library": sorted((x["path"], x["shared"]) for x in n15.szn("library", "list")["folders"]),
        "identity": n15.key,
        "device": n15.szn("status")["device"],
    }
    out["before"] = before
    n15.szn("backup", "save", "/data/home/n15.szbackup")
    keep = mn.DATA / "backup-n15"
    keep.mkdir(exist_ok=True)
    shutil.copy(n15.dir / "home" / "n15.szbackup", keep / "n15.szbackup")
    shutil.copy(root, keep / "root.key")
    shutil.copy(n15.dir / "mn-state.json", keep / "mn-state.json")
    # n01 follows n15, so that what the old install signs after the restore can be seen from outside
    B["n01"].szn("follow", n15.key)
    # the old install, as it was (its data dir), to run beside the restored node
    n15.stop()
    old_copy = keep / "old-data"
    shutil.rmtree(old_copy, ignore_errors=True)
    shutil.copytree(n15.dir, old_copy, symlinks=True)
    results = []
    for revoke in (False, True):
        n15.stop()
        mn.sh(["docker", "rm", "-f", n15.cname], check=False)
        shutil.rmtree(n15.dir)
        n15.dir.mkdir(parents=True)
        (n15.dir / "home").mkdir()
        shutil.copy(keep / "n15.szbackup", n15.dir / "home" / "n15.szbackup")
        st = json.loads((keep / "mn-state.json").read_text())
        n15.state = {k: st[k] for k in ("boot", "records", "lib_done", "graph_done") if k in st}
        n15.state["key"] = st["key"]
        n15.save_state()
        n15.config(n15.state["boot"])
        cmd = ["docker", "run", "--rm", "-i", "--network", "none", "--user", f"{mn.UID}:{mn.UID}", "-e",
               "HOME=/data/home", "-v", f"{n15.dir}:/data", "-v", f"{mn.BIN}:/usr/local/bin/szn:ro", mn.IMAGE, "szn",
               "--data-dir", "/data", "--json", "init", "--recover", "--root-key-out", "/data/root.key", "--backup",
               "/data/home/n15.szbackup"] + (["--revoke-old"] if revoke else [])
        p = mn.sh(cmd, check=False, input=(words + "\n").encode(), timeout=300)
        res = {"revoke_old": revoke, "init_exit": p.returncode,
               "init_err": p.stderr.decode(errors="replace")[-300:].replace(words, "<words>")}
        conf = (n15.dir / "config.toml").read_text()
        res["settings_restored"] = "upload_slots = 3" in conf
        res["bootstrap_in_config"] = [ln for ln in conf.splitlines() if ln.startswith("bootstrap")]
        # the harness's own network settings (the backup's settings may name other ones)
        n15.config(n15.state["boot"], upload_slots=3)
        n15.create()
        n15.start()
        t = time.time()
        after = {
            "following": [x["key"] for x in n15.szn("following")["following"]],
            "groups": sorted((g["id"], g["state"]) for g in n15.szn("group", "list")["groups"]),
            "identity": n15.szn("status")["identity"],
        }
        res["follows_kept"] = after["following"] == before["following"]
        res["groups_after"] = after["groups"]
        res["same_identity"] = after["identity"] == before["identity"]
        # rejoined: sees n04's record again, and its group works (sees the group record)
        e04 = records_of(B["n04"])[0]
        try:
            _, took = wait_for("n15 to get n04's record back", lambda: holds(n15, e04), 300, every=3,
                               on_retry=n15.sync)
            res["feed_back_s"] = round(took, 1)
        except Fail as e:
            res["feed_back_s"] = str(e)
        grec = None
        try:
            r = json.loads(sorted((mn.SCR / "results").glob("groups-*.json"))[-1].read_text())
            grec = r.get("group_record")
        except (IndexError, json.JSONDecodeError):
            pass
        if grec:
            try:
                _, took = wait_for("n15 to see the group record", lambda: holds(n15, grec), 300, every=3)
                res["group_back_s"] = round(took, 1)
            except Fail as e:
                res["group_back_s"] = f"{e}; groups {after['groups']}"
            # does a group member see n15's group node again? n15 posts a group note
            try:
                note = n15.szn("note", grec, "comment", "--text", f"back revoke={revoke}", "--group", gid)["entry"]
                _, took = wait_for("n08 to get n15's note", lambda: holds(B["n08"], note), 300, every=3)
                res["group_note_out_s"] = round(took, 1)
            except Fail as e:
                res["group_note_out_s"] = str(e)
        devs = n15.szn("device", "list")["devices"]
        old = next((d for d in devs if d["key"] == before["device"]), {})
        res["old_device_revoked"] = old.get("revoked")
        # the old device's revocation reaches a follower of... n04 does not follow n15; n15's own feed holders do
        res["seconds"] = round(time.time() - t, 1)
        try:
            res["old_install"] = old_install_check(B, n15, old_copy, grec, gid)
        except Fail as e:
            res["old_install"] = {"error": str(e)}
        results.append(res)
        log(f"backup: {res}")
    out["restores"] = results
    return out


# ---------------------------------------------------------------------------------------------------------------
# 7. Churn


def sqlite_check(n):
    """PRAGMA integrity_check of every SQLite file of a stopped node (host side; the data dir is local disk)."""
    out = {}
    for f in sorted(n.dir.rglob("*.sqlite")):
        try:
            c = sqlite3.connect(f"file:{f}?mode=ro", uri=True, timeout=30)
            r = c.execute("PRAGMA integrity_check").fetchall()
            c.close()
            out[str(f.relative_to(n.dir))] = "ok" if r == [("ok",)] else str(r[:5])
        except sqlite3.Error as e:
            out[str(f.relative_to(n.dir))] = f"error: {e}"
    for f in sorted(n.dir.rglob("downloads.json")):
        try:
            json.loads(f.read_text())
        except (OSError, json.JSONDecodeError) as e:
            out[str(f.relative_to(n.dir))] = f"bad json: {e}"
    return out


class Churn:
    def __init__(self, args, minutes):
        self.B = by_name()
        self.ns = list(self.B.values())
        self.minutes = minutes
        self.stop_at = time.time() + minutes * 60
        self.events = []
        self.notes = []  # (author name, entry)
        self.jobs = []  # dicts
        self.metrics = []
        self.lock = __import__("threading").Lock()
        self.down = set()
        self.partitioned = False
        self.sides = None  # (side a, side b) while partitioned
        self.stable = {"n01", "n03", "n11"}  # never faulted: their memory, threads and handles over the hour
        self.log0 = {n.name: log_size(n) for n in self.ns}
        self.rng = random.Random(args.seed if hasattr(args, "seed") else 7)
        self.started = {n.name: time.time() for n in self.ns}

    def ev(self, what):
        with self.lock:
            self.events.append((round(time.time() - T0s(), 1), what))
        log(f"churn: {what}")

    # faults
    def fault_loop(self):
        while time.time() < self.stop_at - 120:
            time.sleep(self.rng.uniform(15, 35))
            cands = [n for n in self.ns if n.name not in self.stable and n.name not in self.down]
            if len(self.down) >= len(self.ns) * 0.35 or not cands:
                continue
            n = self.rng.choice(cands)
            kind = self.rng.choice(["stop", "kill9", "kill9", "pause", "netem", "netem"])
            if kind == "netem":
                spec = self.rng.choice(["delay 120ms 40ms loss 3%", "loss 15%", "delay 400ms 100ms",
                                        "delay 50ms loss 1% duplicate 1% reorder 5%"])
                try:
                    mn.netem(n, spec)
                except Fail as e:
                    self.ev(f"netem {n.name} failed: {e}")
                    continue
                self.ev(f"netem {n.name} {spec}")
                __import__("threading").Thread(target=self.later, args=(n, "netem-clear", self.rng.uniform(60, 240)),
                                               daemon=True).start()
                continue
            with self.lock:
                self.down.add(n.name)
            try:
                if kind == "stop":
                    n.stop(timeout=60)
                elif kind == "kill9":
                    n.kill9()
                else:
                    n.pause()
            except Exception as e:  # noqa: BLE001
                self.ev(f"{kind} {n.name} failed: {e}")
            self.ev(f"{kind} {n.name}")
            __import__("threading").Thread(target=self.later, args=(n, kind, self.rng.uniform(10, 90)),
                                           daemon=True).start()

    def later(self, n, kind, secs):
        time.sleep(secs)
        try:
            if kind == "netem-clear":
                mn.netem(n, None)
                self.ev(f"netem {n.name} cleared")
                return
            if kind == "pause":
                n.unpause()
            else:
                took = n.start(timeout=240)
                self.started[n.name] = time.time()
                with self.lock:
                    sides = self.sides
                if sides is not None:  # its new network namespace has no routes: back into its side
                    mn.blackhole_to(n, sides[1] if n in sides[0] else sides[0])
                if took > 60:
                    self.ev(f"SLOW START {n.name}: {took:.0f} s")
            self.ev(f"back {n.name} after {kind} ({secs:.0f} s)")
        except Exception as e:  # noqa: BLE001
            self.ev(f"FAILED to bring back {n.name} after {kind}: {e}")
        finally:
            with self.lock:
                self.down.discard(n.name)

    def partition_loop(self):
        # one partition every 20 minutes, 4 minutes long
        while time.time() < self.stop_at - 600:
            time.sleep(min(20 * 60, max(0, self.stop_at - 600 - time.time())))
            if time.time() >= self.stop_at - 600:
                break
            names = [n.name for n in self.ns]
            self.rng.shuffle(names)
            a = [self.B[x] for x in names[: len(names) // 2]]
            b = [self.B[x] for x in names[len(names) // 2:]]
            with self.lock:
                self.sides = (a, b)
            mn.partition(a, b)
            self.partitioned = True
            self.ev(f"partition {[x.name for x in a]} | {[x.name for x in b]}")
            # each side publishes during the partition
            time.sleep(240)
            with self.lock:
                self.sides = None
            mn.partition(a, b, heal=True)
            self.partitioned = False
            left = {n.name: r for n in self.ns if (r := blackholes(n))}
            self.ev("partition healed" + (f"; BLACKHOLES LEFT {left}" if left else ""))

    # workload
    def work_loop(self):
        owners = [n for n in self.ns if (n.state.get("records") or {}).get("album")]
        while time.time() < self.stop_at - 60:
            time.sleep(self.rng.uniform(10, 25))
            up = [n for n in owners if n.name not in self.down]
            if up:
                o = self.rng.choice(up)
                try:
                    e = o.szn("note", rec(o)["entry"], "comment", "--text", f"churn {time.time():.0f}", timeout=60)
                    with self.lock:
                        self.notes.append((o.name, e["entry"]))
                except Fail as ex:
                    self.ev(f"note by {o.name} failed: {str(ex)[:200]}")
            # downloads: at most 4 running
            running = [j for j in self.jobs if j.get("end") is None]
            if len(running) < 4:
                self.start_download()
            self.check_jobs()

    def start_download(self):
        cands = []
        for n in self.ns:
            if n.name in self.down:
                continue
            for f in expected_feeds(n.name) - {n.name}:
                r = rec(self.B[f])
                if r and not any(j["node"] == n.name and j["version"] == r["version"] and j.get("end") is None
                                 for j in self.jobs):
                    cands.append((n, f, r))
        if not cands:
            return
        n, f, r = self.rng.choice(cands)
        try:
            if not holds(n, r["entry"]):
                return
            jid = n.szn("get", r["version"], timeout=120)["id"]
            self.jobs.append({"node": n.name, "from": f, "version": r["version"], "id": jid, "start": time.time(),
                              "end": None, "last_done": -1, "last_change": time.time(), "state": "running"})
            self.ev(f"get {n.name} <- {f} job {jid}")
        except Fail as e:
            self.ev(f"get {n.name} <- {f} refused: {str(e)[-200:]}")

    def check_jobs(self):
        for j in self.jobs:
            if j.get("end") is not None:
                continue
            n = self.B[j["node"]]
            if j["node"] in self.down or not n.running():
                continue
            d = job(n, j["id"])
            if d is not None and d.get("version") != j["version"]:
                d = None  # the number was given again after a restart (numbers restart after the highest unfinished)
            if d is None:
                j["end"] = time.time()
                # finished jobs are not kept across restarts: a job that ended while the node was down or unseen
                # leaves its folder
                a = mn.ALBUM_NODES.get(j["from"])
                base = n.tmpfs_path() if n.opts.get("tmpfs_dl_mb") else n.dl
                folder = base / f"{a[0]} - {a[1]}" if a else None
                if folder is not None and folder.exists():
                    j["state"] = "done-unseen"
                    self.ev(f"job {j['node']} {j['id']} ended unseen (output there; the node restarted)")
                    __import__("shutil").rmtree(folder, ignore_errors=True)
                    n.szn("library", "scan", timeout=600, check=False)
                else:
                    j["state"] = "vanished"
                    self.ev(f"JOB VANISHED {j['node']} job {j['id']} (no output; after a restart?)")
                continue
            j["state"] = d["state"]
            if d["state"] in ("done", "failed", "cancelled"):
                j["end"] = time.time()
                j["error"] = d.get("error")
                j["sources"] = src_names(d)
                j["resumed"] = d.get("resumed_pieces")
                self.ev(f"job {j['node']} {j['id']} {d['state']} in {j['end'] - j['start']:.0f} s "
                        f"{d.get('error') or ''} sources {j['sources']}")
                if d["state"] == "done":
                    remove_output(n, d)
                continue
            done = d.get("pieces_done", 0)
            if done != j["last_done"]:
                j["last_done"], j["last_change"] = done, time.time()
            elif time.time() - j["last_change"] > 300 and not j.get("stuck_reported"):
                src_up = j["from"] not in self.down
                j["stuck_reported"] = True
                self.ev(f"STUCK? {j['node']} job {j['id']} at {done}/{d.get('pieces_total')} for 5 min; source "
                        f"{j['from']} {'up' if src_up else 'down'}; partitioned {self.partitioned}; "
                        f"waiting {d.get('waiting')}")

    # metrics
    def sample_loop(self):
        while time.time() < self.stop_at + 30:
            row = {"t": round(time.time() - T0s(), 1)}
            for n in self.ns:
                if n.name in self.down:
                    continue
                ps = n.proc_stats()
                if ps:
                    ps["uptime"] = round(time.time() - self.started[n.name])
                    row[n.name] = ps
            with self.lock:
                self.metrics.append(row)
            time.sleep(60)


_T0 = time.time()


def T0s():
    return _T0


def s_churn(args):
    c = Churn(args, args.minutes)
    th = __import__("threading")
    threads = [th.Thread(target=c.fault_loop, daemon=True), th.Thread(target=c.partition_loop, daemon=True),
               th.Thread(target=c.work_loop, daemon=True), th.Thread(target=c.sample_loop, daemon=True)]
    for t in threads:
        t.start()
    for t in threads[:3]:
        t.join()
    c.ev("churn over: healing")
    # heal everything
    for n in c.ns:
        try:
            mn.netem(n, None)
        except Fail:
            pass
    names = [n for n in c.ns]
    mn.partition(names, names, heal=True)
    for n in c.ns:
        if n.cstate() == "paused":
            n.unpause()
        if not n.running():
            try:
                n.start()
            except Fail as e:
                c.ev(f"FAILED to start {n.name} at the end: {e}")
    c.down.clear()
    # convergence of every note
    t = time.time()

    def missing():
        miss = []
        for n in c.ns:
            want = [(a, e) for a, e in c.notes if a != n.name and a in expected_feeds(n.name)]
            got = received_at(n, [e for _, e in want])
            miss += [(n.name, a, e[:10]) for a, e in want if e not in got]
        return miss

    last = []
    first = None

    def conv():
        nonlocal last, first
        c.check_jobs()  # jobs end while this waits: see them when they do
        last = missing()
        if first is None:
            first = last
        return not last

    try:
        _, took = wait_for("notes to converge after churn", conv, 600, every=2)
        conv_s = round(took, 1)
    except Fail:
        conv_s = None
    # jobs: let the running ones finish
    end = time.time() + 600
    while time.time() < end and any(j.get("end") is None for j in c.jobs):
        c.check_jobs()
        time.sleep(5)
    for j in c.jobs:
        if j.get("end") is None:
            n = c.B[j["node"]]
            d = job(n, j["id"]) or {}
            j["final"] = {k: d.get(k) for k in ("state", "pieces_done", "pieces_total", "waiting", "error")}
    # how long each note took to reach each node that replicates its author's feed (signed -> stored)
    delays = []
    for n in c.ns:
        want = [(a, e) for a, e in c.notes if a != n.name and a in expected_feeds(n.name)]
        got = received_at(n, [e for _, e in want])
        delays += [round(got[e][1] - got[e][0], 1) for _, e in want if e in got]
    delays.sort()

    def q(f):
        return delays[min(len(delays) - 1, int(f * len(delays)))] if delays else None

    note_delay = {"pairs": len(delays), "median": q(0.5), "p90": q(0.9), "p99": q(0.99),
                  "max": delays[-1] if delays else None, "over_60": sum(1 for d in delays if d > 60)}
    errs = {}
    panics = {}
    for n in c.ns:
        lines, _ = log_errors(n, c.log0[n.name])
        tmpl = {}
        for ln in lines:
            key = re.sub(r"[0-9a-f]{8,}|\d+(\.\d+)?", "#", ln.split(" ", 1)[-1])[:160]
            tmpl[key] = tmpl.get(key, 0) + 1
        errs[n.name] = sorted(tmpl.items(), key=lambda x: -x[1])[:15]
        panics[n.name] = [ln[:300] for ln in lines if "panicked" in ln]
    out = {
        "minutes": args.minutes,
        "events": c.events,
        "notes": len(c.notes),
        "notes_converged_s": conv_s,
        "notes_missing": last[:50],
        "notes_missing_at_heal": first[:100] if first else [],
        "note_delay_s": note_delay,
        "note_entries": c.notes,
        "jobs": c.jobs,
        "jobs_done": sum(1 for j in c.jobs if j.get("state") == "done"),
        "jobs_failed": [j for j in c.jobs if j.get("state") in ("failed", "vanished")],
        "jobs_unfinished": [j for j in c.jobs if j.get("end") is None],
        "metrics": c.metrics,
        "log_lines": errs,
        "panics": panics,
    }
    return out


import re  # noqa: E402


# ---------------------------------------------------------------------------------------------------------------
# 8. Restarts


def s_restarts(args):
    """Every node restarted mid-activity (downloads, syncs, notes): first an orderly restart of all at once, then
    kill -9 of all at once; SQLite integrity checked on every node after each kill, and the downloads resume."""
    B = by_name()
    ns = list(B.values())
    out = {"runs": []}
    for i in range(args.runs):
        kind = "stop" if i % 2 == 0 else "kill9"
        # activity: rate-limited sources; four downloads
        # (downloader, source): the downloaders hold none of the music; each takes about 40 s
        pairs = [("n16", "n05"), ("n10", "n04"), ("n15", "n08"), ("n07", "n09")]
        rates = {"n05": 1_500_000, "n04": 600_000, "n08": 400_000, "n09": 400_000}
        for _, s in pairs:
            B[s].set_config(upload_rate=rates[s])
        par(lambda n: (n.stop(), n.start()), [B[s] for _, s in pairs])
        jobs = {}
        for g, s in pairs:
            r = rec(B[s])
            try:
                wait_record(B[g], r["entry"], timeout=120)
                jobs[g] = (start_get(B[g], r["version"]), r["version"])
            except Fail as e:
                jobs[g] = (None, str(e))
        time.sleep(20)
        # notes being signed while it happens
        for o in ("n06", "n07", "n08"):
            B[o].szn("note", rec(B[o])["entry"], "comment", "--text", f"restart run {i}", check=False)
        progress = {g: (job(B[g], j[0]) or {}).get("pieces_done") for g, j in jobs.items() if j[0]}
        t = time.time()
        if kind == "stop":
            par(lambda n: n.stop(timeout=90), ns)
        else:
            par(lambda n: n.kill9(), ns)
        stop_s = round(time.time() - t, 1)
        integ = {}
        if kind == "kill9":
            for n in ns:
                bad = {k: v for k, v in sqlite_check(n).items() if v != "ok"}
                if bad:
                    integ[n.name] = bad
        t = time.time()
        res = par(lambda n: n.start(timeout=300), ns)
        start = {n.name: (round(v, 1) if not isinstance(v, Exception) else str(v)) for n, v in res.items()}
        results = {}
        for g, (jid, ver) in jobs.items():
            if not jid:
                results[g] = {"error": ver}
                continue
            d, took = wait_job(B[g], jid, timeout=900, stall=300)
            s = summary(d, took)
            s["before"] = progress.get(g)
            results[g] = s
            remove_output(B[g], d)
        run = {"kind": kind, "stop_s": stop_s, "start_s": start, "sqlite_problems": integ, "progress_at_stop": progress,
               "downloads": results}
        out["runs"].append(run)
        log(f"restarts run {i}: {json.dumps(run)[:1500]}")
        for _, s in pairs:
            B[s].set_config(upload_rate=None)
    for s in ("n05", "n04", "n08", "n09"):
        B[s].stop()
        B[s].start()
    return out


# ---------------------------------------------------------------------------------------------------------------
# 3. DHT lookups


def track_ids(holder, entry, k=3):
    v = holder.szn("show", entry, timeout=60)
    r = (v.get("records") or {}).get(entry) or {}
    return [t["pcm_id"] for d in r.get("discs", []) for t in d.get("tracks", [])][:k]


def forget_peers(n):
    """Empties the peer cache of a stopped node: its next start is a bootstrap start."""
    db = n.dir / "net" / "net.sqlite"
    if db.exists():
        c = sqlite3.connect(db)
        try:
            c.execute("DELETE FROM peer_cache")
            c.commit()
        finally:
            c.close()


def cold_restart(n):
    n.stop(timeout=60)
    forget_peers(n)
    return n.start()


def lookup_once(probe, pcm_ids, want_entries, timeout=400):
    """POST /api/lookup on the probe: seconds, records found among `want_entries`, the steps."""
    net = net_of(probe)
    t = time.time()
    v = api(probe, "POST", "/api/lookup", {"pcm_ids": pcm_ids}, timeout=timeout)
    took = round(time.time() - t, 1)
    v = v or {}
    found = sorted({r["entry"] for r in v.get("records", [])} & set(want_entries))
    lk = v.get("lookup") or {}
    steps = lk.get("steps") or []
    peers = {n.peer_id: n.name for n in nodes()}
    step_list = []
    for s in steps:
        p = s.get("peer", "")
        name = next((nm for pid, nm in peers.items() if pid and (p == pid or p.endswith(pid[-8:]))), p[-8:])
        step_list.append(f"{s.get('via')}:{name}:{s.get('entries')}" + (f":ERR {s['error'][:60]}" if s.get("error")
                                                                          else ""))
    return {
        "seconds": took, "found": len(found), "want": len(want_entries), "connected_at_start": net.get("connected"),
        "unknown_after": lk.get("unknown_after"), "error": lk.get("error") or v.get("error") or v.get("raw"),
        "steps": step_list,
    }


def first_piece(n, version, timeout=240):
    """`get` on n: seconds to the first verified piece (the source was found), the sources; the job is then cancelled
    and its output removed."""
    t = time.time()
    p = n.szn_raw("get", version, timeout=300)
    if p.returncode != 0:
        return {"error": p.stderr.decode(errors="replace").strip()[-300:], "seconds": round(time.time() - t, 1)}
    jid = json.loads(p.stdout.decode())["id"]
    res = {"job": jid}
    while True:
        d = job(n, jid) or {}
        if d.get("pieces_done", 0) > 0 or d.get("state") in ("done", "failed", "cancelled", "rebuilding"):
            res.update(seconds=round(time.time() - t, 1), state=d.get("state"), error=d.get("error"),
                       pieces=f"{d.get('pieces_done')}/{d.get('pieces_total')}", sources=src_names(d),
                       waiting=d.get("waiting"))
            break
        if time.time() - t > timeout:
            res.update(seconds=round(time.time() - t, 1), timed_out=True, waiting=d.get("waiting"),
                       state=d.get("state"))
            break
        time.sleep(0.5)
    n.szn("downloads", "cancel", str(jid), timeout=120, check=False)
    d = job(n, jid) or {}
    if d.get("output"):
        remove_output(n, d)
    return res


# (probe, author whose album it replicates): the probe follows (or trusts through a follow) the author.
GET_PAIRS = [("n04", "n05"), ("n10", "n04"), ("n15", "n08"), ("n07", "n09"), ("n06", "n07"), ("n08", "n09"),
             ("n09", "n07"), ("n05", "n06")]


def s_dht(args):
    """Who has a track (orphan lookup by track ID) and who has a release (`get`: time to the first piece), with 0, 30
    and 50 % of the nodes down (stopped: the probe starts cold, bootstrap only; paused: the probe stays connected to
    them). n01 (the bootstrap node) stays up; n16 serves as a mirror."""
    B = by_name()
    ns = list(B.values())
    restart_all_down(ns)
    n16 = B["n16"]
    n16.szn("mirror", "on", timeout=60, check=False)
    # orphan lookup targets: the two sample releases of n11 (Maozon also signed by n12)
    maozon = [rec(B["n11"], "sample0")["entry"], rec(B["n12"], "sample0")["entry"]]
    kugel = [rec(B["n11"], "sample1")["entry"]]
    ids_maozon = track_ids(B["n11"], maozon[0])
    ids_kugel = track_ids(B["n11"], kugel[0])
    holders = {"n11", "n12", "n16"}  # hold those records (authors and followers)
    lookup_probes = ["n02", "n13", "n14", "n15", "n01", "n09", "n10", "n08", "n07", "n06", "n04", "n05"]
    configs = [(0.0, "stop"), (0.3, "stop"), (0.5, "stop"), (0.3, "pause"), (0.5, "pause")]
    used_l, used_g = set(), set()
    rnd = random.Random(args.seed if getattr(args, "seed", None) is not None else 3)
    results = []
    for frac, mode in configs:
        for r in range(args.runs):
            lp = next((p for p in lookup_probes if p not in used_l), None)
            gp = next(((p, a) for p, a in GET_PAIRS if (p, a) not in used_g and p != lp and a != lp), None)
            if lp:
                used_l.add(lp)
            if gp:
                used_g.add(gp)
            keep = {"n01"} | ({lp} if lp else set()) | (set(gp) if gp else set())
            pool = [n for n in ns if n.name not in keep]
            k = round(frac * len(ns))
            down = rnd.sample(pool, k) if k else []
            # at least one holder of the sample records up
            if holders <= {n.name for n in down}:
                down = [n for n in down if n.name != "n11"]
            dn = sorted(n.name for n in down)
            log(f"dht {frac:.0%} {mode} run {r + 1}: down {dn}; lookup probe {lp}; get {gp}")
            if mode == "stop":
                par(lambda n: n.stop(timeout=30), down)
            else:
                par(lambda n: n.pause(), down)
            row = {"down_frac": frac, "mode": mode, "down": dn, "lookup_probe": lp, "get": gp}
            try:
                if mode == "stop":
                    # the probes start cold: peer cache emptied, bootstrap list only
                    for p in filter(None, [lp, gp[0] if gp else None]):
                        cold_restart(B[p])
                    time.sleep(5)
                live_holders = holders - set(dn)
                if lp:
                    a = lookup_once(B[lp], ids_maozon, maozon)
                    a["holders_up"] = sorted(live_holders)
                    b = lookup_once(B[lp], ids_kugel, kugel)
                    row["lookup_maozon"], row["lookup_kugelblitz"] = a, b
                if gp:
                    probe, author = B[gp[0]], B[gp[1]]
                    row["get"] = {"probe": gp[0], "source": gp[1], **first_piece(probe, rec(author)["version"])}
            except Fail as e:
                row["error"] = str(e)
            finally:
                restart_all_down(ns)
            log(f"  {json.dumps(row)[:1500]}")
            results.append(row)

    def rate(key, cond=lambda x: True):
        rows = [x for x in results if isinstance(x.get(key), dict) and cond(x)]
        ok = [x for x in rows if (x[key].get("found", 0) > 0 if key.startswith("lookup") else
                                  (x[key].get("sources") or x[key].get("state") in ("rebuilding", "done")))]
        return f"{len(ok)} of {len(rows)}"

    out = {"runs": results, "summary": {}}
    for frac, mode in configs:
        c = lambda x, f=frac, m=mode: x["down_frac"] == f and x["mode"] == m  # noqa: E731
        out["summary"][f"{int(frac * 100)}%_{mode}"] = {
            "lookup_maozon": rate("lookup_maozon", c), "lookup_kugelblitz": rate("lookup_kugelblitz", c),
            "get_first_piece": rate("get", c),
            "lookup_s": [x["lookup_maozon"]["seconds"] for x in results if c(x) and "lookup_maozon" in x],
            "get_s": [x["get"].get("seconds") for x in results if c(x) and isinstance(x.get("get"), dict)],
        }
    n16.szn("mirror", "off", timeout=60, check=False)
    return out


def replicators(author):
    """The nodes that replicate `author`'s feed (from the graph), the author included."""
    return {x for x in mn.topology() if author in expected_feeds(x)}


def s_dhtsparse(args):
    """As s_dht, but the probes are not in the mesh: each one reaches only n01 (bootstrap) and the nodes that hold
    what it looks for (blackhole routes to every other node), and starts cold. What it finds, it finds through the
    DHT (routing table walks, provider records). Targets: the albums' records by track ID (orphan lookup) and `get`
    of an album from its author (the only source it can reach)."""
    B = by_name()
    ns = list(B.values())
    restart_all_down(ns)
    rnd = random.Random(args.seed if args.seed is not None else 5)
    authors = list(ALBUM_NODES)
    used = set()
    results = []
    pairs = list(GET_PAIRS)
    for frac in (0.0, 0.3, 0.5):
        for r in range(args.runs):
            # orphan lookup target: an album whose author the probe does not replicate
            cands = [(p, a) for a in authors for p in B if a not in expected_feeds(p) and p not in ("n01",)
                     and (p, a) not in used and p != a]
            lp, la = rnd.choice(cands)
            used.add((lp, la))
            gp, ga = pairs[(len(results)) % len(pairs)]
            if gp == lp or ga == lp:
                gp, ga = pairs[(len(results) + 1) % len(pairs)]
            lh = replicators(la)
            keep = {"n01", lp, gp, ga, la}
            pool = [n for n in ns if n.name not in keep and n.name not in lh]
            k = min(len(pool), round(frac * len(ns)))
            down = rnd.sample(pool, k) if k else []
            dn = sorted(n.name for n in down)
            # the probes' reach: n01 and the holders of their target
            reach_l = {"n01"} | lh
            reach_g = {"n01", ga}
            cut_l = [B[x] for x in B if x not in reach_l and x != lp]
            cut_g = [B[x] for x in B if x not in reach_g and x != gp]
            log(f"dhtsparse {frac:.0%} run {r + 1}: down {dn}; lookup {lp} for {la}'s album (holders "
                f"{sorted(lh)}); get {gp} from {ga}")
            row = {"down_frac": frac, "down": dn, "lookup_probe": lp, "lookup_target": la, "holders": sorted(lh),
                   "get_probe": gp, "get_source": ga}
            try:
                par(lambda n: n.stop(timeout=30), down + [B[lp], B[gp]])
                for p in (B[lp], B[gp]):
                    forget_peers(p)
                    p.launch()
                # routes go in once the containers run (their network namespace); before the daemons dial much
                for p, cut in ((B[lp], cut_l), (B[gp], cut_g)):
                    wait_for(f"{p.name} container", lambda p=p: p.running(), 30, every=0.2)
                    mn.partition([p], cut)
                for p in (B[lp], B[gp]):
                    p.wait_ready()
                time.sleep(5)
                entry = rec(B[la])["entry"]
                ids = track_ids(B[la], entry)
                row["lookup"] = lookup_once(B[lp], ids, [entry])
                row["get"] = first_piece(B[gp], rec(B[ga])["version"])
            except Fail as e:
                row["error"] = str(e)
            finally:
                mn.partition([B[lp]], cut_l, heal=True)
                mn.partition([B[gp]], cut_g, heal=True)
                restart_all_down(ns)
            log(f"  {json.dumps(row)[:1500]}")
            results.append(row)
    out = {"runs": results, "summary": {}}
    for frac in (0.0, 0.3, 0.5):
        rows = [x for x in results if x["down_frac"] == frac]
        out["summary"][f"{int(frac * 100)}%"] = {
            "lookup_found": f"{sum(1 for x in rows if (x.get('lookup') or {}).get('found'))} of {len(rows)}",
            "lookup_s": [(x.get("lookup") or {}).get("seconds") for x in rows],
            "get_first_piece": f"{sum(1 for x in rows if (x.get('get') or {}).get('sources'))} of {len(rows)}",
            "get_s": [(x.get("get") or {}).get("seconds") for x in rows],
        }
    return out
