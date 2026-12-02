# nettest: network checks on several machines

`nettest.py` starts Sazanami nodes on several machines (over ssh, or on this machine), gives each a synthetic
album, and runs network checks 18 to 28 between them. Python 3 standard library only.

```
python3 -I tools/nettest/nettest.py HOSTS.json --out DIR [--checks 18,20-23] [options]
```

Each invocation makes a run folder `DIR/run-YYYYmmdd-HHMMSS/` with `nettest.log`, `results.json` (every check's
numbers, written as the run goes), `summary.txt`, a copy of the hosts file, and `logs/<node>.daemon.log` (each
daemon's log, copied back at the end). The exit code is 1 when a check failed or errored, or a node could not be set
up.

## Workflow

| Command | What it does |
|---|---|
| `nettest.py H --out D` | sets the nodes up (reusing what is there), runs checks 18 to 27, stops the daemons |
| `--checks 21,23-25` | only these checks |
| `--setup-only` | sets the nodes up and leaves the daemons running |
| `--keep` | leaves the daemons running after the checks |
| `--teardown` | stops the daemons (`--clean`: and deletes each node's `home` and `data`) |
| `--clean` | after the checks, deletes each node's `home` and `data` |
| `--fresh` | deletes each node's folders first: new identities, new rips |

Nodes keep their state on their own host (`<home>/nettest-state.json`: identity, album record, who they follow), so
`--setup-only`, repeated `--keep` runs and `--teardown` can be mixed. A running daemon is reused. Folders are only
deleted when they hold the harness's `.nettest-home` marker.

**Stop file.** A node with `stop_if_exists` is dropped as soon as that path exists on the machine running nettest
(checked every 2 s and before each step): its daemons and helpers are stopped (`szn stop`, then by PID), it takes
no further part, and checks that needed it report `skip`. For the desktop:
`touch /workspace/sazanami/scratch/milestones/c-desktop-off`.

## Hosts file

```json
{"defaults": {...}, "nodes": [{"name": "pub", ...}, ...]}
```

`defaults` holds node keys that apply to every node (a node's own keys win; `config`, `album`, `lan_config` and
`tcp` are merged key by key) and the run settings below. Keys starting with `_` are comments; any other unknown
key is an error. `hosts.local.json` is the four-node run on one machine; `hosts.example.json` is the VM, the
desktop, a public box and a box behind NAT.

| Node key | Meaning |
|---|---|
| `name` | letters, digits, `_`, `-` |
| `ssh` | `null` for this machine, else the ssh argv up to the destination, e.g. `["ssh", "-p", "41022", "-i", "~/.ssh/key", "root@203.0.113.7"]`. One shared connection per host (ControlMaster, ControlPersist); scripts go to `bash -s` on standard input, so any login shell works |
| `wrap` | argv prefix for every process on that node (daemon, CLI, fixtures, helpers), e.g. a `systemd-run --user --scope -p MemoryMax=…` line |
| `bin` | folder on that host holding `szn` and `szn-fixtures` |
| `upload` | local folder whose `szn` and `szn-fixtures` are copied to `bin` first (when the sha256 differs) |
| `home` | folder on the host's local disk: rips, downloads (`home/dl`), logs, state. `~/` and `{name}` are expanded |
| `data` | the node's data dir (SQLite: local disk only); default `home/data` |
| `config` | extra `config.toml` keys (`p2p_listen`, `p2p_external`, `relay_server`, `data_relay`, `hole_punching`, `mdns`, `upnp`, `assume_reachable`, `upload_rate`, …). nettest sets `api_listen 127.0.0.1:0`, `accuraterip false`, `download_dir`, small caches, `sync_interval_secs 15`, `announce_tick_secs 2`, `rescan_minutes 0`, `watch false`, `mdns false`, `upnp false`, and `bootstrap` (unless given here) |
| `bootstrap` | `true`: the other nodes get this node's addresses as `bootstrap` |
| `bootstrap_addrs` | the addresses to give for it (default: its `p2p_external` and listen addresses; loopback only when every node is on this machine) |
| `expect` | reachability verdict expected: `public`, `private` or `unknown` (check 19) |
| `expect_relay` | must hold a relay reservation (check 20); default: `expect` is `private` |
| `album` | `{"seed", "tracks", "seconds"}` of its own album (default seed: position in the file, from 1; keep seeds under 1000), or `false` for none |
| `site` | nodes on one site share a network (check 22 judges pairs on different sites); default: the ssh host |
| `stop_if_exists` | a path on this machine; see Stop file |
| `lan` | how many LAN instances this node's host runs for check 26 (default 0) |
| `lan_config` | extra `config.toml` keys for those instances; `{i}` is the instance number |
| `lan_netns` | `true`: the host's LAN instances share a private network namespace (`unshare -rn`: loopback and a dummy interface), so that a run on one machine does not meet other nodes of the real LAN. Needs unprivileged user namespaces, `ip` and `nsenter` |
| `tcp` | check 28 receiver: `{"listen": "0.0.0.0:4002", "addr": "203.0.113.7:41002"}` (`addr`: how others reach it; default the ssh host, or 127.0.0.1 between nodes of one host) |
| `log_level` | `SZN_LOG` of the daemon (default `info`) |

| Run setting (in `defaults`) | Default | Used by |
|---|---|---|
| `resume_album` | `{"tracks": 3, "seconds": 60}` | 25 (two albums per run) |
| `resume_rate` | 2000000 | 25: the source's `upload_rate`, bytes/s, so the download lasts long enough to interrupt |
| `resume_pause` | 20 | 25: seconds the source stays stopped |
| `toc_album` | `{"tracks": 1, "seconds": 20}` | 24 (one album per run) |
| `lan_album` | `{"tracks": 2, "seconds": 60}` | 26 (one per LAN instance) |
| `throughput_mb` | 100 | 28: MiB per transfer |

Sizes: about 10 MB per minute of audio. With the defaults a run moves about (nodes × 32 MB) for check 23, 64 MB
for 25, 3 × 21 MB for 26, plus `throughput_mb` per check 28 pair.

## Checks

Order: 18, 19, 20, 24, 21, 22, 23, 25, 26, 27, 28. A check whose nodes are missing reports `skip`.

| Check | Needs | Passes when |
|---|---|---|
| 18 bootstrap | a `bootstrap` node and another | each other node connects to a bootstrap node and has routing peers > 0. Seconds from launch to each; for a daemon already running, it is restarted (peer cache kept) |
| 19 reachability | nodes with `expect` | `net.reach.reachability` equals `expect` within `--reach-timeout` (180 s); reports external addresses, AutoNAT tests, Kademlia mode |
| 20 relay | nodes with `expect_relay` | each holds a reserved relay on a node that serves as relay; reports that node's reservations and circuits |
| 21 feeds over the DHT | two nodes with albums | every node follows (and trusts) every other node's key and syncs until `search` finds their album, within `--sync-timeout`; seconds per pair, then the connections and their paths |
| 22 paths | connected nodes | no NATed pair (both `expect private`, different sites) has a direct path, and no cross-site connection is direct over a private address; reports path kinds per pair, hole punch counts and errors. `skip` when no such pair is connected |
| 23 downloads | two nodes with albums | a ring (each node downloads the next node's album), plus both ways for `--both-ways X:Y,…`: all complete. Bytes, seconds, MB/s, sources, and the path kinds from the change of `reach.paths` on every node |
| 24 TOC lookup | two nodes with albums (`--toc-pair X:Y`) | Y imports a new album under a second identity nobody follows (`--no-share`); X writes the same album (same seed) outside its library and runs `szn whois` on a track: Y's record is found; reports `via` and every step |
| 25 resume | two nodes with albums (`--resume-pair X:Y`) | Y (at `resume_rate`) serves two new albums. X's daemon is killed (-9) at ≥ 30 % and restarted: the download completes with resumed pieces. Then Y is stopped at ≥ 30 % for `resume_pause` s and restarted: X's download stays running and completes |
| 26 LAN (mDNS) | two LAN instances (`lan`) | instances with no bootstrap and mDNS on find each other, follow and sync both ways, download both ways, and a third instance downloads one album from two sources |
| 27 UPnP | a node with `upnp: true` (or `--upnp-node`) | `reach.upnp` is `mapped`, the router lists the mapping, `--upnp-peer` (default: a node on another site) connects to the external address, and the mapping is gone after the daemon stops. `skip` when no gateway answers SSDP |
| 28 TCP throughput | `--throughput X:Y,…` | X sends `throughput_mb` MiB to Y over a plain TCP connection: MB/s, to compare with 23 and 26 |

Options for the checks: `--both-ways`, `--toc-pair`, `--resume-pair`, `--upnp-node`, `--upnp-peer`, `--throughput`,
`--throughput-mb`, `--reach-timeout`, `--sync-timeout`, `--dl-timeout` (see `--help`).

Each node's download folder holds `nettest-keep.txt`: szn keeps a library folder's index when the folder is
empty, so a deleted download would still look present, and fetching it again would fail.

## igd.py

`python3 -I tools/nettest/igd.py list` lists the UPnP gateways on the LAN and their port mappings (read only).
Check 27 runs it on the node's host. Tests: `python3 -I tools/nettest/test_igd.py`.
