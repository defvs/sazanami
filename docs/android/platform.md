# Android: the platform layer

How the node behaves on a phone and how the app keeps it running: networking in Rust, the foreground service, jobs,
notifications, permissions and battery. The exact formats are in SPEC.md (§8, §10); this file says what was decided
and why.

## Phone networking

### QUIC on Android 17 kernels

Some Android 17 kernels refuse a `sendmsg` that carries the ECN control message with `EIO`, where others say
`EINVAL`. quinn-udp 0.5 falls back to sending without it only on `EINVAL`, so QUIC sent nothing and every QUIC
connection failed silently (TCP still worked). quinn fixed it in quinn-udp 0.6.2, but quinn 0.11 (and so libp2p-quic
0.14) needs quinn-udp 0.5.

- `vendor/quinn-udp` is quinn-udp 0.5.16 with the one-line fix (`EIO` as well as `EINVAL` turns the fallback on),
  used through `[patch.crates-io]` in the workspace `Cargo.toml`.
- Drop the copy when libp2p-quic moves to quinn 0.12 / quinn-udp 0.6.2 or later.

### QUIC connection migration

libp2p-quic 0.14 turns QUIC connection migration off on the server side. A phone that moves between Wi-Fi and mobile
data, or whose carrier NAT rebinds its port, then loses every connection it accepted.

- `vendor/libp2p-quic` is libp2p-quic 0.14.0 with a `server_migration` field on its `Config`.
- Every node accepts migration (`NodeConfig::quic_migration`, on for desktop nodes too): it costs nothing, and a
  desktop node is what a phone is connected to when it moves.

### Timers

Every keep-alive and probe wakes the phone's radio, which then stays in high power for several seconds. A phone uses
longer timers (`szn_net::Timers::phone`):

| Timer | Desktop | Phone |
|---|---|---|
| QUIC keep-alive | 5 s | 25 s |
| QUIC idle timeout | 10 s | 60 s (under the 65 s median carrier NAT timeout) |
| Ping | 15 s | 2 min |
| Identify | 5 min | 30 min, pushed at once when the listen addresses change |
| Kademlia bootstrap | 5 min | 30 min, and after a network change |
| AutoNAT probe | 5 s | 60 s |
| Announce tick | 60 s | 5 min (`announce_tick_secs`) |

### The phone profile

The setting `net_profile` (`desktop` or `phone`, restart) picks the timers above and these defaults. The Android
build defaults to `phone`; the desktop app and the CLI to `desktop`.

- A DHT client always (never answers DHT queries for others, even with a public IPv6 address).
- No AutoNAT server and no relay server, whatever `relay_server` says for the public node. Group nodes serve as relays
  for their members only when `relay_server` is on.
- mDNS and UPnP off by default (they stay restart settings, as on the desktop; the prototype shows the restart note).

### Switches the app flips while the node runs

The app reports the device's default network with `POST /api/network` (SPEC §10) on every change; the daemon derives
three switches and applies them to the public node and every group node at once, with no restart:

| Switch | Off when |
|---|---|
| Serving (pieces, files, announces, relay reservations) | on a phone before its first report; with no network; with Data Saver on; on a metered network while `wifi_only` is on |
| Downloads | held on a metered network while `wifi_only` is on, until the user allows them (`metered_downloads`, kept until the node stops). A held download shows `waiting: metered` |
| Local network (mDNS, UPnP, dials to LAN addresses) | without the local network permission (Android 17); on mobile data; with no network |

- The local network switch gates dials in the transport, so addresses learned from identify or the DHT cannot reach
  the LAN either. Turning it off closes the open LAN connections; mDNS and UPnP stop (UPnP removes its mappings first,
  within 10 s).
- Serving off answers `busy` to piece, file and `Have` requests, stops announcing and drops relay reservations.
- `wifi_only` (on by default, live) is the "serve and download only on Wi-Fi" setting. Off: the phone serves and
  downloads on mobile data too (still not with Data Saver).
- On a metered network the sync loop waits `metered_sync_interval_secs` (15 min by default, live) instead of
  `sync_interval_secs`.
- A desktop node gets no report and keeps every switch on.

### Network changes

A report whose opaque `network` name differs from the last one means the device moved. Each node then starts over
on the new network at once instead of waiting for its timers:

- forgets the external addresses it learned (keeps configured ones), the AutoNAT verdicts and candidates;
- drops its relay reservations (and their cooldowns) and takes new ones;
- closes relayed and TCP connections (QUIC ones migrate);
- recreates mDNS and UPnP;
- redials the bootstrap peers and runs a Kademlia bootstrap;
- wakes the sync loop.

The app debounces the system's callbacks (2 s) so a flapping network makes one report.

### Left as they are

- Addresses: candidates come from identify and are advertised only once AutoNAT confirms them, so carrier NAT
  (100.64/10), CLAT (192.0.0.0/29) and link-local addresses are not advertised without extra filtering.
- Proposal for the owner: a desktop node keeps sending a QUIC keep-alive every 5 s on each connection, which also
  wakes a connected phone's radio. Desktop nodes could use 15 s keep-alive and 30 s idle for peers that look like
  phones (or for everyone). Not changed: it changes how fast desktops notice dead peers.
