#!/usr/bin/env python3
"""A small, partly hostile Sazanami world for the web UI's browser tests: six local nodes on 127.0.0.1 with made-up
releases, curators, notes and identities, driven only through the `szn` command.

    heavy run --mem 8G --label sazanami-d:seed -- python3 -I tools/uitest/seed.py \\
        --bin DIR --data ~/.cache/sazanami/d/seed --scratch /workspace/sazanami/scratch/d/seed [--follow] [--keep]
    python3 -I tools/uitest/seed.py --stop --data ~/.cache/sazanami/d/seed

`--data` holds the node data folders (SQLite: a local disk, never NFS) and `state.json`; `--scratch` holds the
generated releases, libraries and bob's download folder. Both are emptied first. Without `--keep` the run sets up,
checks, prints a summary and stops every node (a self-check); with `--keep` the nodes stay up, bob's one-time login
URL is printed, and `--stop` stops them later. `--follow` makes bob follow alice and carol; without it bob follows
nobody. `--bob-port N` puts bob's API on 127.0.0.1:N.

Module use: `setup(bin_dir, data_dir, scratch_dir, follow=False, bob_port=0) -> state` and `teardown(state)`.

`state.json`: `nodes` (per node: data_dir, api, pid, key, link, name, peer_id, p2p, download_dir, token_file, log),
`night_choir` and `mallory_key`; `records` (entry, version, title, artist, toc_id, tracks, files with blob hashes) by
short name: harbor_alice, harbor_alice_dave (dave's record of alice's version), harbor_dave, tides, long, hostile,
quiet_erin, morning_bob; `notes` and `entries` (carol's); `shared_track` (on Harbor Lights and Collected Tides);
`retitled_track`; `blobs`; `paths`; `hostile` (the hostile strings) and `hostile_import` (what the importer did with
them); `reviews`; `erin_lookup`; `bob_ui_url` (one use); `checks`; `setup_seconds`.

The nodes (every name is made up):
- alice publishes "Harbor Lights" (a CD rip with log, cue, cover and scans), "Collected Tides" (digital, one track
  the same audio as a Harbor Lights track) and a hostile release whose fields, file names and extras hold markup;
- carol (hostile profile) follows alice, trusts dave, blocks mallory, writes notes on Harbor Lights, and serves
  "Long Crossing" (about 60 MB) at a low upload rate;
- dave publishes a second version of Harbor Lights (same TOC) and a second record of alice's version;
- erin, followed and trusted by nobody, publishes "Quiet Harbour";
- mallory is a key only;
- bob is the UI user: two identities (Bob and Night Choir), a shared library folder with his own release and a
  renamed, retagged copy of erin's files (found only by an orphan lookup), a library folder that is not shared with a
  rip to import, and a rip outside every library folder.
"""

import argparse
import concurrent.futures
import json
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "e2e"))
import e2e  # noqa: E402

from PIL import Image, ImageDraw, ImageFilter  # noqa: E402

T0 = time.time()

# Bytes per second carol serves: Long Crossing (about 60 MB) takes over a minute to download from her.
CAROL_UPLOAD_RATE = 900_000
STORE = "Fictional Store"

# The hostile strings (peer-controlled text the UI must show as text).
H_ALBUM = '<img src=x onerror="window.__pwned=1">Tag Soup'
H_ARTIST = "<script>window.__pwned=2</script>The Escapers"
H_TRACK1 = '"><svg onload=window.__pwned=3>'
LONG_WORD = ("Lanternkeeperharborwavebreakglass" * 4)[:120]
H_TRACK2 = (
    "‮evil‬ Z̤͔ͧ̑̓ä͖̭̈̇lͮ̒ͫ"
    "ǧ̗͚̚o̙̔ͮ̇͐̇ \U0001f3b5"
    "\U0001f468‍\U0001f469‍\U0001f467 שלום a​b‍c " + LONG_WORD
)
H_NOTES_FILE = '<b>notes &amp; "more".txt'  # "</b>" cannot be in a file name (its "/")
H_SCAN = "Scans/<img src=x onerror=alert(1)>.jpg"
H_LOG_LINE = '<script>alert("log")</script>'
H_CUE_LINE = "REM COMMENT \"<script>alert('cue')</script>\""
H_M3U_LINE = "javascript:alert(1)"
H_SVG = "<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert('svg')\">"
H_FAKE_PNG = "<html><script>alert('png')</script></html>"
H_CAROL_NAME = "<b>Carol</b><img src=x onerror=alert(4)>"
H_CAROL_ABOUT = "Curating since 2019. See https://example.com/carol and javascript:alert(5)"
H_NOTE = '<a href="javascript:alert(6)">click</a> see https://example.com/notes & <i>this</i>'

HOSTILE = {
    "album": H_ALBUM,
    "artist": H_ARTIST,
    "track1": H_TRACK1,
    "track2": H_TRACK2,
    "notes_file": H_NOTES_FILE,
    "scan_file": H_SCAN,
    "log_line": H_LOG_LINE,
    "cue_line": H_CUE_LINE,
    "m3u_line": H_M3U_LINE,
    "svg": H_SVG,
    "fake_png": H_FAKE_PNG,
    "carol_name": H_CAROL_NAME,
    "carol_about": H_CAROL_ABOUT,
    "note": H_NOTE,
}

HARBOR_TITLES = ["Lamplighter's Round", "Breakwater", "Salt on the Glass", "Fog Signal"]
SHARED = 2  # Harbor Lights track 2 ("Breakwater") is also track 2 of Collected Tides
TIDES_TITLES = ["Undertow", "Breakwater", "Low Water Mark"]
LONG_TITLES = ["Departure Hymn", "Open Water", "Night Watch", "The Long Swell", "Landfall", "Harbour Bells"]
QUIET_TITLES = ["Still Mooring", "Grey Pier"]
MORNING_TITLES = ["Dial Tone Sunrise", "Static Breakfast"]


def log(msg):
    print(f"[{time.time() - T0:6.1f}s] {msg}", flush=True)


Fail = e2e.Fail
need = e2e.need
run = e2e.run
wait_for = e2e.wait_for


# ---------------------------------------------------------------------------------------------------------------
# Images


def abstract_image(w, h, seed):
    """A colourful abstract pattern: a two-colour gradient under translucent shapes, slightly blurred, then lines."""
    rng = random.Random(seed)

    def colour(a=255):
        hue = rng.random()
        import colorsys

        r, g, b = colorsys.hsv_to_rgb(hue, 0.55 + 0.45 * rng.random(), 0.6 + 0.4 * rng.random())
        return (int(r * 255), int(g * 255), int(b * 255), a)

    c1, c2 = colour()[:3], colour()[:3]
    grad = Image.linear_gradient("L").rotate(rng.choice([0, 45, 90, 135]), expand=False).resize((w, h))
    base = Image.composite(Image.new("RGB", (w, h), c1), Image.new("RGB", (w, h), c2), grad).convert("RGBA")
    layer = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    for _ in range(28):
        x, y = rng.randrange(-w // 4, w), rng.randrange(-h // 4, h)
        s = rng.randrange(min(w, h) // 10, min(w, h) // 2)
        kind = rng.random()
        if kind < 0.5:
            d.ellipse([x, y, x + s, y + s], fill=colour(rng.randrange(60, 170)))
        elif kind < 0.8:
            pts = [(x + rng.randrange(s), y + rng.randrange(s)) for _ in range(rng.randrange(3, 6))]
            d.polygon(pts, fill=colour(rng.randrange(60, 170)))
        else:
            d.rectangle([x, y, x + s, y + s // 3], fill=colour(rng.randrange(60, 170)))
    img = Image.alpha_composite(base, layer.filter(ImageFilter.GaussianBlur(max(1, min(w, h) // 300))))
    d = ImageDraw.Draw(img)
    for _ in range(12):
        x0, y0, x1, y1 = (rng.randrange(w), rng.randrange(h), rng.randrange(w), rng.randrange(h))
        d.line([x0, y0, x1, y1], fill=colour(220), width=max(1, min(w, h) // rng.randrange(80, 300)))
    return img.convert("RGB")


def disc_image(w, seed):
    """A scan of a disc: rings on a light background."""
    rng = random.Random(seed)
    img = Image.new("RGB", (w, w), (236, 234, 228))
    d = ImageDraw.Draw(img)
    for k in range(40, 0, -1):
        r = w * 0.48 * k / 40
        g = 150 + rng.randrange(80)
        d.ellipse([w / 2 - r, w / 2 - r, w / 2 + r, w / 2 + r], fill=(g, g - rng.randrange(30), g + rng.randrange(30)))
    r = w * 0.08
    d.ellipse([w / 2 - r, w / 2 - r, w / 2 + r, w / 2 + r], fill=(236, 234, 228))
    return img


def save_jpeg(img, path, quality=88):
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, "JPEG", quality=quality)


def save_png(img, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, "PNG", optimize=False)


# ---------------------------------------------------------------------------------------------------------------
# Releases


def safe_name(s):
    """A file name for text that may hold a path separator."""
    return s.replace("/", "-")


def copy(src, dst):
    """A copy of a file or folder by `cp` (copy_file_range: far quicker than shutil on the NFS scratch share)."""
    run(["cp", "-r", "--reflink=auto", src, dst])


def flac_tags(path, tags):
    """Replaces every tag of a FLAC file."""
    run(["metaflac", "--remove-all-tags"] + [f"--set-tag={k}={v}" for k, v in tags] + [path])


def read_log(path):
    raw = path.read_bytes()
    return raw[2:].decode("utf-16-le") if raw[:2] == b"\xff\xfe" else raw.decode("utf-8")


def write_log(path, text):
    path.write_bytes(b"\xff\xfe" + text.encode("utf-16-le"))


def retag_rip(src, dst, seed, artist, album, titles, date, *, log_header=None, log_extra=(), cue_extra=(),
              file_titles=None):
    """A `szn-fixtures --album` rip moved to dst with made-up names: track files renamed, tags, cue and log rewritten
    to them (the log's TOC and CRCs left as they were)."""
    dst.mkdir(parents=True, exist_ok=True)
    old_artist, old_album = f"Synthetic Artist {seed}", f"Synthetic Album {seed}"
    file_titles = file_titles or titles
    names = {}
    tracks = sorted(src.glob("*.flac"))
    need(len(tracks) == len(titles), f"{src}: {len(tracks)} tracks, {len(titles)} titles")
    for n, (f, title, ftitle) in enumerate(zip(tracks, titles, file_titles), 1):
        new = f"{n:02d} - {safe_name(ftitle)}.flac"
        names[f.name] = new
        os.rename(f, dst / new)
        flac_tags(dst / new, [("ARTIST", artist), ("ALBUMARTIST", artist), ("ALBUM", album), ("TITLE", title),
                              ("TRACKNUMBER", str(n)), ("TOTALTRACKS", str(len(titles))), ("DATE", date)])
    stem = safe_name(f"{artist} - {album}") if not log_header else "rip"
    # The cue: names, then extra lines after the REM lines.
    cue_src = next(src.glob("*.cue"))
    lines = []
    for line in cue_src.read_text().splitlines():
        m = re.match(r'(\s*)(FILE|TITLE|PERFORMER) "(.*)"(.*)$', line)
        if m:
            ind, key, val, rest = m.groups()
            if key == "FILE":
                val = names[val]
            elif val == old_artist:
                val = artist if '"' not in artist else "The Escapers"
            elif val == old_album:
                val = album if '"' not in album else "Tag Soup"
            elif val.startswith("Noise "):
                k = int(val.split()[1])
                val = file_titles[k - 1]
            line = f'{ind}{key} "{val}"{rest}'
        lines.append(line)
    rems = [i for i, x in enumerate(lines) if x.startswith("REM ")]
    at = (rems[-1] + 1) if rems else 0
    lines[at:at] = list(cue_extra)
    (dst / f"{stem}.cue").write_text("\r\n".join(lines) + "\r\n")
    # The log: album line, folder and file names; extra lines after the drive line and at the end.
    text = read_log(next(src.glob("*.log")))
    text = text.replace(f"{old_artist} / {old_album}", log_header or f"{artist} / {album}")
    text = text.replace(f"{old_artist} - {old_album}", stem)
    for old, new in names.items():
        text = text.replace(old[:-5] + ".wav", new[:-5] + ".wav")
    if log_extra:
        out = []
        for line in text.split("\r\n"):
            out.append(line)
            if line.startswith("Used drive"):
                out += ["", *log_extra]
            if line == "No errors occurred":
                out += ["", *log_extra]
        text = "\r\n".join(out)
    write_log(dst / f"{stem}.log", text)
    return [dst / names[f.name] for f in tracks]


def synth_tracks(folder, artist, album, titles, seed, seconds, date, numbers=None):
    """Made-up digital tracks: FLAC of noise, tagged."""
    folder.mkdir(parents=True, exist_ok=True)
    rng = random.Random(seed)
    out = []
    for k, title in enumerate(titles):
        n = numbers[k] if numbers else k + 1
        raw = rng.randbytes(44100 * 4 * seconds)
        f = folder / f"{n:02d} - {safe_name(title)}.flac"
        cmd = ["flac", "-s", "-f", "--force-raw-format", "--endian=little", "--sign=signed", "--channels=2",
               "--bps=16", "--sample-rate=44100", f"-TARTIST={artist}", f"-TALBUMARTIST={artist}", f"-TALBUM={album}",
               f"-TTITLE={title}", f"-TTRACKNUMBER={n}", f"-TDATE={date}", "-o", f, "-"]
        subprocess.run([str(c) for c in cmd], input=raw, check=True, capture_output=True)
        out.append(f)
    return out


def fixture_album(bin_dir, gen, name, seed, tracks, seconds):
    run([bin_dir / "szn-fixtures", gen, "--album", name, seed, tracks, seconds])
    return gen / name


def make_inputs(bin_dir, scratch):
    """Every release folder, generated (nothing is read from outside the scratch folder)."""
    gen = scratch / "gen"
    gen.mkdir(parents=True)
    p = SimpleNamespace()
    p.alice_lib, p.carol_lib, p.dave_lib, p.erin_lib = (scratch / n / "lib" for n in ("alice", "carol", "dave", "erin"))
    p.shared, p.inbox, p.loose = scratch / "bob" / "shared", scratch / "bob" / "inbox", scratch / "bob" / "loose"
    p.downloads = scratch / "bob" / "downloads"
    p.harbor = p.alice_lib / "The Lantern Keepers - Harbor Lights"
    p.tides = p.alice_lib / "The Lantern Keepers - Collected Tides"
    p.hostile = p.alice_lib / "Tag Soup &amp; Escapes"
    p.long = p.carol_lib / "Northbound Choir - Long Crossing"
    p.harbor_dave = p.dave_lib / "Harbor Lights [EAC rip]"
    p.harbor_copy = p.dave_lib / "The Lantern Keepers - Harbor Lights"
    p.quiet = p.erin_lib / "Pale Meridian - Quiet Harbour"
    p.morning = p.shared / "Bob - Morning Static"
    p.erin_copy_dir = p.shared / "unsorted"
    p.my_rip = p.inbox / "My Rip"
    p.second_rip = p.loose / "Second Rip"
    p.avatar = scratch / "alice" / "avatar.jpg"
    for d in (p.alice_lib, p.carol_lib, p.dave_lib, p.erin_lib, p.shared, p.inbox, p.loose, p.downloads):
        d.mkdir(parents=True, exist_ok=True)

    def harbor():
        src = fixture_album(bin_dir, gen, "harbor", 11, 4, 6)
        tracks = retag_rip(src, p.harbor, 11, "The Lantern Keepers", "Harbor Lights", HARBOR_TITLES, "2003")
        save_jpeg(abstract_image(1200, 1200, 11), p.harbor / "Cover.jpg", quality=90)
        save_jpeg(abstract_image(1000, 1400, 12), p.harbor / "Scans" / "Back.jpg", quality=85)
        save_png(disc_image(700, 13), p.harbor / "Scans" / "Disc.png")
        # Collected Tides: Harbor Lights' track 2, the same audio under other tags, between two new tracks.
        synth_tracks(p.tides, "The Lantern Keepers", "Collected Tides", [TIDES_TITLES[0], TIDES_TITLES[2]], 21, 5,
                     "2009", numbers=[1, 3])
        shared = p.tides / f"02 - {TIDES_TITLES[1]}.flac"
        copy(tracks[SHARED - 1], shared)
        flac_tags(shared, [("ARTIST", "The Lantern Keepers"), ("ALBUMARTIST", "The Lantern Keepers"),
                           ("ALBUM", "Collected Tides"), ("TITLE", TIDES_TITLES[1]), ("TRACKNUMBER", "2"),
                           ("DATE", "2009")])
        save_jpeg(abstract_image(800, 800, 22), p.tides / "Cover.jpg")
        # dave's copy of alice's files: the same audio, DATE changed.
        copy(p.harbor, p.harbor_copy)
        for f in sorted(p.harbor_copy.glob("*.flac")):
            run(["metaflac", "--remove-tag=DATE", "--set-tag=DATE=2004", f])
        return tracks

    def hostile():
        src = fixture_album(bin_dir, gen, "hostile", 61, 3, 4)
        d = p.hostile
        retag_rip(src, d, 61, H_ARTIST, H_ALBUM, [H_TRACK1, H_TRACK2, "Plain Ending"], "2011",
                  file_titles=["Opening", "Long Name", "Plain Ending"],
                  log_header=f"{H_ARTIST} / {H_ALBUM}", log_extra=[H_LOG_LINE, f"     {H_LOG_LINE}"],
                  cue_extra=[H_CUE_LINE])
        (d / H_NOTES_FILE).write_text("Liner notes & <b>bold</b> claims.\n")
        save_jpeg(abstract_image(400, 400, 62), d / H_SCAN)
        (d / "Scans" / "evil.svg").write_text(
            f'<?xml version="1.0"?>\n{H_SVG}\n<rect width="10" height="10"/>\n</svg>\n')
        (d / "folder.png").write_text(H_FAKE_PNG + "\n")
        (d / "Tag Soup.m3u").write_text(
            "#EXTM3U\n#EXTINF:4,<script>alert('m3u')</script>\n" + H_M3U_LINE + "\n"
            + "".join(f"{f.name}\n" for f in sorted(d.glob("*.flac"))))

    def long():
        src = fixture_album(bin_dir, gen, "long", 41, len(LONG_TITLES), 60)
        retag_rip(src, p.long, 41, "Northbound Choir", "Long Crossing", LONG_TITLES, "2016")
        save_jpeg(abstract_image(600, 600, 42), p.long / "Cover.jpg")

    def dave():
        src = fixture_album(bin_dir, gen, "harbor-dave", 12, 4, 6)
        retag_rip(src, p.harbor_dave, 12, "The Lantern Keepers", "Harbor Lights", HARBOR_TITLES, "2003")
        save_jpeg(abstract_image(400, 400, 14), p.harbor_dave / "folder.jpg")

    def erin():
        tracks = synth_tracks(p.quiet, "Pale Meridian", "Quiet Harbour", QUIET_TITLES, 31, 4, "2021")
        save_jpeg(abstract_image(500, 500, 32), p.quiet / "cover.jpg")
        # bob's copy: other names and tags, the same audio.
        p.erin_copy_dir.mkdir(parents=True, exist_ok=True)
        copies = []
        for k, f in enumerate(tracks):
            c = p.erin_copy_dir / f"track_{'ab'[k]}.flac"
            copy(f, c)
            flac_tags(c, [("TITLE", f"Unknown Track {k + 1}"), ("ARTIST", "Unknown Artist")])
            run(["metaflac", "--add-padding=4321", c])
            copies.append(c)
        return copies

    def bob():
        synth_tracks(p.morning, "Bob", "Morning Static", MORNING_TITLES, 51, 4, "2026")
        save_jpeg(abstract_image(600, 600, 52), p.morning / "Cover.jpg")
        run([bin_dir / "szn-fixtures", gen, "tracks-flac8-eac"])
        os.rename(gen / "tracks-flac8-eac", p.my_rip)
        save_jpeg(abstract_image(500, 500, 53), p.my_rip / "Cover.jpg")
        save_jpeg(abstract_image(320, 240, 54), p.my_rip / "IMG_0042.jpg")
        (p.my_rip / "rip notes.txt").write_text("Ripped on a borrowed drive. Track 0 is a hidden pre-gap track.\n")
        fixture_album(bin_dir, p.loose, "Second Rip", 71, 2, 4)
        save_jpeg(abstract_image(128, 128, 81), p.avatar)

    with concurrent.futures.ThreadPoolExecutor(6) as ex:
        jobs = {k: ex.submit(f) for k, f in
                [("harbor", harbor), ("hostile", hostile), ("long", long), ("dave", dave), ("erin", erin),
                 ("bob", bob)]}
        res = {k: j.result() for k, j in jobs.items()}
    p.harbor_tracks = res["harbor"]
    p.erin_copies = res["erin"]
    shutil.rmtree(gen)
    return p


# ---------------------------------------------------------------------------------------------------------------
# Nodes


class SeedNode(e2e.Node):
    """An e2e node whose daemon runs in a session of its own (it outlives the script with --keep)."""

    def __init__(self, name, scratch):
        super().__init__(name)
        self.dl = scratch / name / "downloads"

    def launch(self):
        api = self.dir / "api.json"
        if api.exists():
            api.unlink()
        logf = open(self.dir / "daemon.log", "ab")
        env = dict(os.environ, SZN_LOG=os.environ.get("SZN_LOG", "info"))
        self.proc = subprocess.Popen(
            [e2e.ARGS.szn, "--data-dir", self.dir, "daemon"], stdout=logf, stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL, env=env, start_new_session=True,
        )
        logf.close()

    def api(self):
        return json.loads((self.dir / "api.json").read_text())


SMALL = {"track_cache_bytes": 256 << 20, "outboard_cache_bytes": 64 << 20, "entry_cache_bytes": 64 << 20}


def import_sign(node, path, *flags):
    review, signed = e2e.import_release(node, path, *flags)
    need(signed is not None, f"{node.name}: the import of {path.name} is blocked: "
         f"{[f for f in review.get('findings', []) if f.get('severity') == 'blocking']}")
    return review, signed


def record_info(node, signed):
    """What the tests need of a signed record: IDs, tracks, files with their blobs."""
    entry = signed["entry"]
    page = node.szn("show", entry)
    rec = page["records"][entry]
    tracks = [{"disc": d.get("n"), "n": t["n"], "pcm_id": t["pcm_id"], "title": t.get("title"), "path": t.get("path")}
              for d in rec["discs"] for t in d["tracks"]]
    files = [{"path": f.get("path"), "role": f["role"], "blob": f["blob"], "size": f["size"]} for f in rec["files"]]
    tocs = [d["cd"].get("toc_id") for d in rec["discs"] if d.get("cd")]
    return {"entry": entry, "version": signed["version"], "author": node.key, "title": rec["title"],
            "artist": rec["artist"], "date": rec.get("date"), "kind": rec["kind"], "folder": rec["folder"],
            "toc_id": tocs[0] if tocs else None, "tracks": tracks, "files": files}


def summarize_review(review):
    return {
        "files": [{"path": f.get("path"), "role": f.get("role")} for f in review.get("files", [])],
        "findings": [{k: f.get(k) for k in ("severity", "kind", "file", "message", "text") if f.get(k) is not None}
                     for f in review.get("findings", [])],
    }


def setup(bin_dir, data_dir, scratch_dir, follow=False, bob_port=0):
    """Builds the world (fresh data and scratch folders) and returns the state (also written to state.json)."""
    t0 = time.time()
    bin_dir, data_dir, scratch_dir = (Path(x).resolve() for x in (bin_dir, data_dir, scratch_dir))
    for d in (data_dir, scratch_dir):
        need(len(d.parts) >= 4 and d != Path.home(), f"refusing to empty {d}")
    need(not str(data_dir).startswith("/workspace/"), "node data folders must be on a local disk, not /workspace")
    need((bin_dir / "szn").exists() and (bin_dir / "szn-fixtures").exists(), f"szn or szn-fixtures not in {bin_dir}")
    for d in (data_dir, scratch_dir):
        if d.exists():
            shutil.rmtree(d)
        d.mkdir(parents=True)
    e2e.ARGS = SimpleNamespace(data=data_dir, scratch=scratch_dir, szn=bin_dir / "szn", bin=bin_dir, boot_addr=None)
    e2e.NODES.clear()
    nodes = {}
    state = {"bin": str(bin_dir), "data": str(data_dir), "scratch": str(scratch_dir), "follow": follow, "nodes": {}}
    try:
        _setup(bin_dir, data_dir, scratch_dir, follow, bob_port, nodes, state)
    except BaseException:
        log("setup failed: stopping the nodes")
        _stop_nodes(nodes.values())
        raise
    state["setup_seconds"] = round(time.time() - t0, 1)
    (data_dir / "state.json").write_text(json.dumps(state, indent=2, ensure_ascii=False) + "\n")
    state["_nodes"] = nodes
    return state


def _setup(bin_dir, data_dir, scratch_dir, follow, bob_port, nodes, state):
    with concurrent.futures.ThreadPoolExecutor(2) as ex:
        inputs_job = ex.submit(make_inputs, bin_dir, scratch_dir)

        # Identities: five nodes, and mallory's key in a folder of its own (no daemon).
        for name in ("alice", "carol", "dave", "erin", "bob"):
            nodes[name] = SeedNode(name, scratch_dir)
        mallory = SeedNode("mallory", scratch_dir)
        with concurrent.futures.ThreadPoolExecutor(6) as ex2:
            for f in [ex2.submit(n.init) for n in list(nodes.values()) + [mallory]]:
                f.result()
        e2e.NODES.pop("mallory", None)
        shutil.rmtree(scratch_dir / "mallory", ignore_errors=True)
        state["mallory_key"] = mallory.key
        log("identities made")

        alice, carol, dave, erin, bob = (nodes[n] for n in ("alice", "carol", "dave", "erin", "bob"))
        alice.config(**SMALL)
        alice.start()
        boot = [alice.p2p_addr()]
        carol.config(bootstrap=boot, upload_rate=CAROL_UPLOAD_RATE, **SMALL)
        dave.config(bootstrap=boot, **SMALL)
        erin.config(bootstrap=boot, **SMALL)
        e2e.start_all([carol, dave, erin])
        addrs = [n.p2p_addr() for n in (alice, carol, dave, erin)]
        bob.config(bootstrap=addrs, api_listen=f"127.0.0.1:{bob_port}", **SMALL)
        bob.start()
        log("nodes up")
        p = inputs_job.result()
        log("releases generated")

    # Profiles, identities and library folders.
    alice.szn("profile", "set", "--name", "Alice", "--about", "Ripping my shelf, one disc at a time.",
              "--avatar", p.avatar)
    carol.szn("profile", "set", "--name", H_CAROL_NAME, "--about", H_CAROL_ABOUT)
    dave.szn("profile", "set", "--name", "Dave")
    erin.szn("profile", "set", "--name", "Erin")
    bob.szn("profile", "set", "--name", "Bob")
    night = bob.szn("identity", "new", "--root-key-out", bob.dir / "night-choir.key", "--label", "bob desk")
    bob.szn("profile", "set", "--as", night["fp"][:8], "--name", "Night Choir")
    night_link = bob.szn("link", "--as", "night choir")["link"]
    for n, lib in ((alice, p.alice_lib), (carol, p.carol_lib), (dave, p.dave_lib), (erin, p.erin_lib),
                   (bob, p.shared)):
        n.szn("library", "add", lib, "--share")
    bob.szn("library", "add", p.inbox, "--no-share")

    # Imports, one node per thread.
    def alice_imports():
        r = {}
        r["harbor_alice"] = import_sign(alice, p.harbor)
        r["tides"] = import_sign(alice, p.tides, "--digital", "--store", STORE)
        r["hostile"] = import_sign(alice, p.hostile, "--set", f"title={H_ALBUM}", "--set", f"artist={H_ARTIST}")
        return r

    def dave_imports():
        return {"harbor_dave": import_sign(dave, p.harbor_dave), "harbor_alice_dave": import_sign(dave, p.harbor_copy)}

    with concurrent.futures.ThreadPoolExecutor(5) as ex:
        jobs = [
            ex.submit(alice_imports),
            ex.submit(dave_imports),
            ex.submit(lambda: {"long": import_sign(carol, p.long)}),
            ex.submit(lambda: {"quiet_erin": import_sign(erin, p.quiet, "--digital", "--store", STORE)}),
            ex.submit(lambda: {"morning_bob": import_sign(bob, p.morning, "--digital", "--store", STORE)}),
        ]
        imported = {}
        for j in jobs:
            imported.update(j.result())
    author = {"harbor_alice": alice, "tides": alice, "hostile": alice, "harbor_dave": dave,
              "harbor_alice_dave": dave, "long": carol, "quiet_erin": erin, "morning_bob": bob}
    records = {k: record_info(author[k], s) for k, (_, s) in imported.items()}
    reviews = {k: summarize_review(r) for k, (r, _) in imported.items()}
    log("releases signed: " + ", ".join(f"{k} {v['entry'][:10]}" for k, v in records.items()))
    need(records["harbor_alice_dave"]["version"] == records["harbor_alice"]["version"],
         "dave's copy of alice's Harbor Lights is not the same version")
    need(records["harbor_dave"]["version"] != records["harbor_alice"]["version"], "dave's rip is alice's version")

    # carol: follows alice, trusts dave, blocks mallory, writes notes.
    carol.szn("follow", alice.key)
    trust = carol.szn("trust", dave.key, "--reason", "Clean secure rips, every time.")
    block = carol.szn("block", state["mallory_key"], "--reason", "Spam releases.")
    ha, hd = records["harbor_alice"], records["harbor_dave"]
    wait_for("carol to hold alice's Harbor Lights", lambda: e2e.has_record(carol, ha["entry"]), 120, every=1,
             on_retry=carol.sync)
    retitled = next(t for t in ha["tracks"] if t["n"] == 3)
    notes = {
        "metadata": carol.szn("note", ha["entry"], "metadata", "--field", "DATE=2003-05-14",
                              "--field", "LABEL=Tidewater Records", "--text", "Date and label from the obi strip."),
        "metadata_track": carol.szn("note", f"track:{retitled['pcm_id']}", "metadata",
                                    "--field", "TITLE=Salt on the Glass (Reprise)", "--text", "Title on the back."),
        "preferred": carol.szn("note", f"version:{ha['version']}", "preferred", "--text", "The best rip of this."),
        "bad_rip": carol.szn("note", f"version:{hd['version']}", "bad-rip", "--text", "Clicks in track 3."),
        "comment": carol.szn("note", ha["entry"], "comment", "--text", H_NOTE),
    }
    notes = {k: v["entry"] for k, v in notes.items()}
    log("carol's notes published")

    # bob.
    if follow:
        bob.szn("follow", alice.key)
        bob.szn("follow", carol.key)
    peer_ids = {n.name: n.peer_id for n in (alice, carol, dave, erin)}

    def connected():
        have = {x.get("peer") for x in bob.szn("peers")["peers"]}
        return set(peer_ids.values()) <= have

    wait_for("bob to connect to every node", connected, 60, every=1)

    # The orphan lookup of a copy of erin's files.
    qe = records["quiet_erin"]

    def erin_found():
        v = bob.szn("whois", p.erin_copies[0])
        recs = [r for t in v["tracks"] for r in t["records"]]
        return v if any(r["entry"] == qe["entry"] for r in recs) else None

    who = wait_for("bob's whois to find erin's record", erin_found, 60, every=2)
    steps = (who.get("lookups") or {}).get("steps", [])
    via = [s for s in steps if s.get("stored")]
    erin_rec = next(r for t in who["tracks"] for r in t["records"] if r["entry"] == qe["entry"])
    need(erin_rec["author"].get("class") == "unknown", f"erin is not unknown to bob: {erin_rec['author']}")
    log(f"bob's whois found erin's record (author unknown) through {len(via)} lookup step(s)")

    checks = []
    if follow:
        want = ["harbor_alice", "harbor_alice_dave", "harbor_dave", "tides", "hostile", "long"]

        def synced():
            missing = [k for k in want if not e2e.has_record(bob, records[k]["entry"])]
            if missing:
                raise Fail(f"bob misses {missing}")
            page = bob.szn("show", ha["entry"])
            got = {n["id"] for n in page["notes"]}
            if not set(notes.values()) <= got:
                raise Fail(f"bob shows {len(got & set(notes.values()))}/{len(notes)} of carol's notes")
            return page

        page = wait_for("bob to sync alice, carol and dave", synced, 120, every=1, on_retry=bob.sync)
        checks += check_page(page, records, notes, "bob")
        hits = {h["entry"] for h in bob.szn("search", "Harbor Lights")}
        need({ha["entry"], hd["entry"], records["harbor_alice_dave"]["entry"]} <= hits,
             "bob's search for Harbor Lights misses a record")
        need(any(h["entry"] == records["long"]["entry"] for h in bob.szn("search", "Long Crossing")),
             "bob's search misses Long Crossing")
        checks.append("bob's search finds the three Harbor Lights records and Long Crossing")
        hostile_page = bob.szn("show", records["hostile"]["entry"])
        rec = hostile_page["records"][records["hostile"]["entry"]]
        need(rec.get("visible", True), "the hostile release is not visible to bob")
        checks.append("bob shows the hostile release")
    else:
        fl = bob.szn("following")
        need(not fl["following"] and not fl["trusted"], f"bob follows or trusts someone: {fl}")
        checks.append("bob follows nobody")
        page = wait_for("carol to sync dave", lambda: (lambda pg: pg if len(pg["versions"]) >= 2 else None)(
            carol.szn("show", ha["entry"])), 120, every=1, on_retry=carol.sync)
        checks += check_page(page, records, notes, "carol")

    # Long Crossing's audio is in carol's library only: no other node has a library folder holding it, and bob's
    # download folder is empty.
    for n in (alice, dave, erin, bob):
        for f in n.szn("library", "list")["folders"]:
            need(not (p.long == Path(f["path"]) or Path(f["path"]) in p.long.parents), f"{n.name} holds Long Crossing")
    need(not any(p.downloads.iterdir()), "bob's download folder is not empty")
    libs = {f["path"]: f["shared"] for f in bob.szn("library", "list")["folders"]}
    need(libs.get(str(p.shared)) is True and libs.get(str(p.inbox)) is False, f"bob's library folders: {libs}")
    need(not any(Path(x) == p.second_rip or Path(x) in p.second_rip.parents for x in libs), "Second Rip is in a library")
    ids = bob.szn("identity", "list")["identities"]
    need([x["key"] for x in ids] == [bob.key, night["key"]] and all(x["state"] == "active" for x in ids),
         f"bob's identities: {ids}")
    checks.append("Long Crossing only in carol's library; bob: shared and unshared library folders as planned, "
                  "Second Rip outside them, two active identities (Bob, Night Choir)")

    ui = bob.szn("ui")
    state["nodes"] = {}
    for n in (alice, carol, dave, erin, bob):
        api = n.api()
        state["nodes"][n.name] = {
            "data_dir": str(n.dir), "api": f"http://{api['addr']}", "pid": n.proc.pid, "key": n.key,
            "link": n.szn("link")["link"], "name": n.szn("profile").get("name"), "peer_id": n.peer_id,
            "p2p": n.p2p_addr(), "download_dir": str(n.dl), "log": str(n.dir / "daemon.log"),
            "token_file": str(n.dir / "api.token"),
        }
        need(api.get("pid") in (None, n.proc.pid), f"{n.name}: api.json names PID {api.get('pid')}")
    state["nodes"]["carol"]["upload_rate"] = CAROL_UPLOAD_RATE
    state["long_audio_bytes"] = sum(f.stat().st_size for f in p.long.glob("*.flac"))
    state["night_choir"] = {"key": night["key"], "fp": night["fp"], "link": night_link, "name": "Night Choir"}
    state["mallory"] = {"key": state["mallory_key"], "data_dir": str(data_dir / "mallory")}
    state["records"] = records
    state["reviews"] = reviews
    state["notes"] = notes
    state["entries"] = {"carol_trusts_dave": trust["entry"], "carol_blocks_mallory": block["entry"]}
    shared = next(t for t in records["harbor_alice"]["tracks"] if t["n"] == SHARED)
    state["shared_track"] = {"pcm_id": shared["pcm_id"], "title": shared["title"],
                             "harbor_n": SHARED, "tides_n": SHARED, "tides_title": TIDES_TITLES[1]}
    state["retitled_track"] = {"pcm_id": retitled["pcm_id"], "title": retitled["title"],
                               "suggested": "Salt on the Glass (Reprise)"}
    state["blobs"] = {k: {f["path"] or f["role"]: f["blob"] for f in r["files"]} for k, r in records.items()}
    state["paths"] = {
        "alice_lib": str(p.alice_lib), "carol_lib": str(p.carol_lib), "dave_lib": str(p.dave_lib),
        "erin_lib": str(p.erin_lib), "harbor_alice": str(p.harbor), "tides": str(p.tides),
        "hostile": str(p.hostile), "long": str(p.long), "harbor_dave": str(p.harbor_dave),
        "harbor_alice_dave": str(p.harbor_copy), "quiet_erin": str(p.quiet),
        "bob_shared": str(p.shared), "bob_inbox": str(p.inbox), "bob_loose": str(p.loose),
        "morning_bob": str(p.morning), "my_rip": str(p.my_rip), "second_rip": str(p.second_rip),
        "erin_copies": [str(x) for x in p.erin_copies], "bob_downloads": str(p.downloads),
    }
    state["hostile"] = list(HOSTILE.values())
    state["hostile_by_field"] = HOSTILE
    state["hostile_import"] = hostile_import(reviews["hostile"], records["hostile"])
    state["erin_lookup"] = {"file": str(p.erin_copies[0]), "steps": len(steps), "stored_steps": len(via),
                            "note": "bob's whois already ran: erin's record is in bob's unknown-author cache"}
    state["bob_ui_url"] = ui.get("url")
    state["checks"] = checks


def hostile_import(review, record):
    """What the importer did with the hostile release's files: names mapped by the path rules, roles, warnings."""
    mapped = {}
    for f in review["findings"]:
        m = re.match(r'Name changed to meet the path rules: "(.*)" becomes "(.*)"$', f.get("message", ""))
        if f.get("kind") == "NameMapped" and m:
            mapped[m.group(1).replace('\\"', '"')] = m.group(2).replace('\\"', '"')
    return {
        "mapped_names": mapped,
        "roles": {f["path"] or f["role"]: f["role"] for f in record["files"]},
        "warnings": [f["message"] for f in review["findings"] if f.get("severity") in ("warning", "blocking")],
        "thumbnail": any(f["role"] == "thumb" for f in record["files"]),
    }


def check_page(page, records, notes, who):
    """The Harbor Lights release page: two versions (dave's flagged, alice's preferred, with two records), carol's
    five notes, and Collected Tides under "also on"."""
    ha, hd, had = records["harbor_alice"], records["harbor_dave"], records["harbor_alice_dave"]
    vs = {v["version"]: v for v in page["versions"]}
    need(ha["version"] in vs and hd["version"] in vs, f"{who}: Harbor Lights versions {list(vs)}")
    va, vd = vs[ha["version"]], vs[hd["version"]]
    need(set(va["records"]) == {ha["entry"], had["entry"]}, f"{who}: alice's version records {va['records']}")
    need(va["preferred"] and va["rank"] == 1, f"{who}: alice's version not preferred first: {va}")
    need(vd["flagged"], f"{who}: dave's version not flagged: {vd}")
    also = {r["entry"] for a in page["also_on"] for r in a["records"]}
    need(records["tides"]["entry"] in also, f"{who}: Collected Tides not under 'also on'")
    kinds = sorted(n["kind"] for n in page["notes"] if n["id"] in notes.values())
    need(len(kinds) == len(notes), f"{who}: notes shown {kinds}")
    return [f"{who}: Harbor Lights has 2 versions (alice's preferred first with 2 records, dave's flagged), "
            f"notes {kinds}, Collected Tides under 'also on'"]


# ---------------------------------------------------------------------------------------------------------------
# Stopping


def _alive(pid, data_dir):
    """Whether PID is still a daemon of that data folder (not a reused PID)."""
    try:
        cmd = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    return str(data_dir).encode() in cmd and b"daemon" in cmd


def _stop_pids(items, timeout=60):
    """items: [(name, data_dir, pid, Popen or None)]. Asks each daemon to stop, waits, then kills by PID."""
    szn = Path(e2e.ARGS.szn) if e2e.ARGS else None
    for name, d, pid, proc in items:
        if _alive(pid, d) and szn:
            subprocess.run([str(szn), "--data-dir", str(d), "stop"], capture_output=True, timeout=30)
    end = time.time() + timeout
    for name, d, pid, proc in items:
        while _alive(pid, d) and time.time() < end:
            if proc is not None and proc.poll() is not None:
                break
            time.sleep(0.2)
        if _alive(pid, d):
            log(f"{name} (PID {pid}) did not stop in time: killing it")
            os.kill(pid, signal.SIGKILL)
        if proc is not None:
            proc.wait(30)


def _stop_nodes(nodes):
    _stop_pids([(n.name, n.dir, n.proc.pid, n.proc) for n in nodes if n.proc is not None])


def teardown(state):
    """Stops every daemon of a setup (by PID) and waits for them to exit."""
    if state.get("_nodes"):
        _stop_nodes(state["_nodes"].values())
        return
    if e2e.ARGS is None:
        e2e.ARGS = SimpleNamespace(szn=Path(state["bin"]) / "szn")
    _stop_pids([(k, Path(v["data_dir"]), v["pid"], None) for k, v in state["nodes"].items()])


# ---------------------------------------------------------------------------------------------------------------
# Self-check extras


def check_slow(state):
    """bob starts downloading Long Crossing from carol; after a few seconds the rate must put the whole download over
    40 s. Cancelled at once."""
    bob = state["_nodes"]["bob"]
    long = state["records"]["long"]
    j = bob.szn("get", long["version"])
    jid = j["id"]
    t = time.time()
    try:
        d = wait_for("bob's download to start", lambda: (lambda d: d if d.get("pieces_done", 0) >= 2 else None)(
            e2e.job(bob, jid)), 60, every=0.5)
        t1, p1 = time.time(), d["pieces_done"]
        time.sleep(6)
        d = e2e.job(bob, jid)
        rate = (d["pieces_done"] - p1) / (time.time() - t1)
        total = d["pieces_total"]
        est = time.time() - t + (total - d["pieces_done"]) / max(rate, 1e-6)
    finally:
        bob.szn("downloads", "cancel", str(jid))
    wait_for("the cancel", lambda: e2e.job(bob, jid)["state"] == "cancelled", 60, every=0.5)
    need(est >= 40, f"Long Crossing would download in {est:.0f} s")
    return f"Long Crossing from carol: {rate:.2f} pieces/s, {total} pieces, about {est:.0f} s in all (cancelled)"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", type=Path, help="folder with the szn and szn-fixtures binaries")
    ap.add_argument("--data", type=Path, required=True, help="node data folders and state.json (local disk)")
    ap.add_argument("--scratch", type=Path, help="generated releases, libraries and downloads")
    ap.add_argument("--follow", action="store_true", help="bob follows alice and carol")
    ap.add_argument("--keep", action="store_true", help="leave the nodes running")
    ap.add_argument("--bob-port", type=int, default=0, help="bob's API port (0: any)")
    ap.add_argument("--stop", action="store_true", help="stop the nodes of a kept run")
    a = ap.parse_args()
    if a.stop:
        st = json.loads((a.data / "state.json").read_text())
        teardown(st)
        log("nodes stopped")
        return 0
    if not a.bin or not a.scratch:
        ap.error("--bin and --scratch are needed")
    state = None

    def on_signal(sig, _):
        log(f"signal {sig}: stopping the nodes")
        for n in list(e2e.NODES.values()):
            if n.proc is not None and n.proc.poll() is None:
                os.kill(n.proc.pid, signal.SIGTERM)
        sys.exit(130)

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    state = setup(a.bin, a.data, a.scratch, follow=a.follow, bob_port=a.bob_port)
    print()
    print(f"Set up in {state['setup_seconds']} s ({'bob follows alice and carol' if a.follow else 'bob follows nobody'})")
    for k, n in state["nodes"].items():
        print(f"  {k:6} {n['api']:24} PID {n['pid']:<8} {n['key']}")
    for k, r in state["records"].items():
        print(f"  {k:18} entry {r['entry'][:16]}  version {r['version'][:16]}  {r['title']!r}")
    for c in state["checks"]:
        print(f"  check: {c}")
    hi = state["hostile_import"]
    for old, new in hi["mapped_names"].items():
        print(f"  hostile release: file name {old!r} recorded as {new!r}")
    print(f"  hostile release: roles {hi['roles']}")
    for w in hi["warnings"]:
        print(f"  hostile release: import warning: {w}")
    print(f"  state: {Path(a.data).resolve() / 'state.json'}")
    if a.keep:
        print()
        print(f"bob's login (works once, for 5 minutes): {state['bob_ui_url']}")
        print(f"Stop: python3 -I {Path(__file__).resolve()} --stop --data {Path(a.data).resolve()}")
        return 0
    ok = True
    try:
        if a.follow:
            print(f"  check: {check_slow(state)}")
    except Exception as e:
        ok = False
        print(f"  FAILED: {e}")
    finally:
        teardown(state)
    left = [k for k, n in state["nodes"].items() if _alive(n["pid"], Path(n["data_dir"]))]
    print(f"Nodes stopped; still running: {left or 'none'}")
    return 0 if ok and not left else 1


if __name__ == "__main__":
    sys.exit(main())
