"""What the check modules share: keys, processes, a node of its own, clicks inside an item."""

import json
import os
import subprocess
import time
from pathlib import Path

from driver import need

QT_CONTROL = 0x04000000
QT_ALT = 0x08000000
QT_SHIFT = 0x02000000


def js_str(s):
    return json.dumps(s)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    # A zombie is not running.
    try:
        return Path(f"/proc/{pid}/stat").read_text().split()[2] != "Z"
    except OSError:
        return False


def gone(pid, timeout=30):
    end = time.time() + timeout
    while alive(pid) and time.time() < end:
        time.sleep(0.2)
    return not alive(pid)


def daemon_pid(data_dir):
    """The pid in a node's api.json (None without one)."""
    f = Path(data_dir) / "api.json"
    if not f.exists():
        return None
    try:
        return json.loads(f.read_text()).get("pid")
    except (OSError, ValueError):
        return None


def szn(t, *args, data_dir=None, env=None, timeout=120):
    """`szn --json …` (no passphrase anywhere on its command line)."""
    cmd = [str(t.bin / "szn"), "--json"]
    if data_dir:
        cmd += ["--data-dir", str(data_dir)]
    cmd += [str(a) for a in args]
    e = {k: v for k, v in os.environ.items() if k not in ("SZN_DATA_DIR", "SZN_CONFIG", "SZN_PASSPHRASE")}
    e.update(env or {})
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, env=e, stdin=subprocess.DEVNULL)
    need(r.returncode == 0, f"szn {args[0]}: {r.stderr.strip()[-300:]}")
    return json.loads(r.stdout) if r.stdout.strip() else None


def node_config(t, extra=None):
    """A test node's settings: the seeded world as its bootstrap, local addresses only, small caches."""
    boot = [t.st["nodes"][n]["p2p"] for n in ("alice", "carol", "dave", "erin")]
    conf = {
        "api_listen": "127.0.0.1:0", "p2p_listen": ["/ip4/127.0.0.1/tcp/0"], "bootstrap": boot, "mdns": False,
        "upnp": False, "relay_server": False, "assume_reachable": True, "accuraterip": False,
        "sync_interval_secs": 15, "announce_tick_secs": 2, "rescan_minutes": 0, "watch": False,
        "track_cache_bytes": 64 << 20, "outboard_cache_bytes": 16 << 20, "entry_cache_bytes": 16 << 20,
    }
    conf.update(extra or {})
    return "".join(f"{k} = {json.dumps(v)}\n" for k, v in conf.items())


def own_node(t, name):
    """A node of its own (made with `szn init`, not running), for the connection checks."""
    d = t.data / name
    if not (d / "identities").exists():
        d.mkdir(parents=True, exist_ok=True)
        szn(t, "init", "--root-key-out", d / "root.key", data_dir=d)
        dl = t.scratch / f"{name}-dl"
        dl.mkdir(parents=True, exist_ok=True)
        (d / "config.toml").write_text(node_config(t, {"download_dir": str(dl)}))
    return d


def click_in(app, outer_name, match_js, inner_name, right=False):
    """Clicks the `inner_name` item inside the `outer_name` item for which `match_js` (with `x` the outer item) is
    true."""
    app.frame()
    ok = app.js(f"""
        const x = d.findAll({js_str(outer_name)}).find((x) => {match_js});
        if (!x) return false;
        const b = d.within(x, {js_str(inner_name)});
        if (!b) return false;
        d.click(b, {'Qt.RightButton' if right else 'Qt.LeftButton'});
        return true;""")
    need(ok, f"no {inner_name} in a {outer_name} where {match_js}")


def menu(app, bar, item):
    """Opens a menu of the menu bar (`file`, `view`) and picks one of its items."""
    app.click(f"menu-{bar}")
    app.wait(f"the {bar} menu", f"return !!d.find({js_str(item)});")
    app.click(item)
