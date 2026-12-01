# MVP plan

## Scope

The MVP is complete for one user story: rippers and buyers publish releases, curators vouch for them, other users
find, verify and download them as they were published, and orphan tracks get their provenance back. CLI first; a
simple UI once the owner has confirmed the whole stack works from the CLI. Private groups come right after the MVP.

In:
- Audio: FLAC, WAV, AIFF, ALAC (symphonia); TAK, APE, WavPack, TTA (ffmpeg, local files only). Track rips and
  image + cue rips (separate or embedded cue). 16/44 CD and hi-res digital. Folders and ZIPs (stored or deflated,
  CP932 entry names).
- CD rips: EAC (English and Japanese) and XLD logs, cue sheets (Shift-JIS, lossy ANSI, UTF-8/16), log scoring, CRC
  binding, AccurateRip lookup.
- Digital releases: store, URL, original file hashes, corroboration.
- Tags snapshot, embedded pictures, every release file with its relative path, thumbnails; downloads rebuild the
  release as a folder or ZIP; optional curator corrections.
- Fake-lossless warning (spectral check).
- Identity: root key, device keys, revocation, profile, follow links, domain check.
- Curators: trust/untrust/block/unblock (with topics), notes (preferred, bad_rip, metadata, same_release,
  duplicate, comment), supersede, retract, priority order, ranking with reasons.
- Library: shared/not-shared folders, scan, watch, caches, import of rip folders, ZIPs and store downloads, `whois`.
- Network: libp2p swarm, Kademlia provider records, bootstrap (peer cache, mainline rendezvous, built-in list),
  relays on public nodes, Negentropy feed sync, record lookup by track/TOC (local, peers, DHT; mirror mode), pieces
  with outboards, partial seeding, several peers per download, upload limits.
- Local search (SQLite FTS5 trigram, Japanese normalisation, romanised fields).
- Security: path rules, local API token and Host check, pure-Rust decoding of peer data, size caps.
- Daemon with a local HTTP API; CLI on top; web UI on top of the same API (last).

Right after the MVP: private groups and friend-to-friend.

Later: lossy formats, gap-split aliases, offset-tolerant CD/digital matching, byte-exact rebuilds and torrent
cross-seeding, CTDB, MusicBrainz and VGMdb lookups, Bloom filter exchange, spam limits beyond follow-only, Windows and
macOS builds, log signature checks (may slip in if cheap), announcing single orphan tracks, tit-for-tat.

## Owner's samples

`/workspace/sazanami/samples/` (read-only, never committed), as the scene shares them, in ZIPs:
- `cd/`: 7 releases, per-track FLAC 16/44, EAC 1.6 logs in English (UTF-16LE, with checksum, secure mode, gaps
  appended to previous), cue sheets with Japanese characters replaced by the ripper's ANSI code page, `.m3u`,
  `Cover.jpg` (also embedded in every FLAC), `Scans/`. Mixed stored and deflated ZIP members.
- `digital/`: 4 Bandcamp ZIPs, FLAC 16/44 and 24/44, store tags (`COMMENT=Visit https://….bandcamp.com`), embedded
  cover, `cover.png`, one with extra artwork PNGs.

Not covered by the samples, so tests use synthetic or public fixtures: XLD logs, Japanese EAC logs, image + cue rips,
HTOA, TAK/APE/WavPack, Shift-JIS cues, CP932 ZIP names, hi-res above 48 kHz.

## Repository layout

```
Cargo.toml            workspace
crates/szn-audio      decode (files and ZIP members), canonical PCM, pcm_id, CRC32, AccurateRip, pieces,
                      outboards, FLAC encode, tags snapshot and re-embed, thumbnails, fake-lossless check
crates/szn-rip        cue and log parsing, encodings, log scoring, folder/ZIP classification, binding checks,
                      AccurateRip client
crates/szn-model      keys, entries, CBOR, device/revoke rules, record types, path rules
crates/szn-store      SQLite: library index, entries, blobs, FTS search, groups, trust, ranking
crates/szn-net        libp2p swarm, bootstrap, DHT keys, peer protocols, download scheduler, partial seeding
crates/szn-daemon     daemon, local HTTP API, later the web UI
crates/szn-cli        the `szn` binary
tools/                fixture generator, test harness scripts
docs/                 DESIGN.md, SPEC.md, PLAN.md
```

## CLI (target)

```
szn init                           create root key (to move offline) and this device's key
szn device add|revoke|list         (add and revoke need the root key file)
szn daemon                         run the node
szn library add <dir> --share|--no-share | list | remove | scan | status
szn import <dir|zip> [--digital --store <s> --url <u> --as-downloaded]   sign a release record
szn import --candidates            rip folders, ZIPs and store downloads found in the library
szn whois <file>                   records for a file (or a file inside a ZIP), log check results
szn search <text>
szn show <id>                      group, versions, records, ranking reasons
szn log <entry> [--disc n]         print a log with its check results
szn get <version|entry> [--to <dir>] [--zip] [--layout tracks|image] [--apply-corrections]
szn follow <link|key> [--topic t] | unfollow | following [--order <keys…>]
szn profile set --name --about --domain
szn link                           my follow link
szn trust|untrust|block|unblock <key> [--topic t] [--reason r]
szn note <target> <kind> [--text] [--field k=v] [--other <target>]
szn retract <entry>
szn import <dir|zip> --supersedes <entry>
szn mirror on|off                  announce recs/toc keys for every feed held
szn status | peers
```

## Phases

### Phase A: four agents in parallel

Each agent works in its own worktree and crate, against the formats in SPEC.md. The main session first creates the
workspace skeleton and the shared ID types in `szn-model`, so the agents compile against the same IDs.

- **A1 audio** (`szn-audio`, `tools/fixtures`): decoders (files and ZIP members), canonical PCM, pcm_id, CRC32
  variants, AccurateRip v1/v2, image slicing, pieces, outboards, piece FLAC encoding and decoding, the "raw audio
  bytes hash" cache key, tags snapshot read and re-embed, thumbnails, fake-lossless check. A fixture generator that
  writes synthetic rips (noise and tones; FLAC at several levels, WAV, WavPack; track and image layouts; HTOA) with
  matching synthetic EAC and XLD logs.
- **A2 rip** (`szn-rip`): cue parser (separate and embedded, INDEX 00/01, HTOA, encodings), EAC and XLD log parsers
  (English, Japanese), log scoring with a deduction list, TOC extraction, binding checks against audio values,
  AccurateRip lookup client, folder and ZIP classification (CD rip, store download, plain album) with roles for every
  file.
- **A3 model and store** (`szn-model`, `szn-store`): entry encoding, signing, device and revoke rules, path rules;
  the SQLite schema for library files (including ZIP members), track locations, entries, blobs, follows; FTS trigram
  search with Japanese normalisation; album grouping; trust computation with priority order; ranking with reasons;
  supersede and retract.
- **A4 net** (`szn-net`): libp2p swarm with QUIC/TCP, Noise, Kademlia (`/szn/kad/1`), identify, mDNS, relay client
  and server, DCUtR, AutoNAT, UPnP; bootstrap (peer cache, mainline rendezvous, built-in list); the peer protocols in
  SPEC §8 against traits for the store and audio source, including Negentropy sync; the download scheduler with
  partial seeding and upload limits; a local multi-node test harness (N nodes on localhost).

### Phase B: integration (one or two agents)

`szn-daemon` and `szn-cli`: wire the crates, the local HTTP API (token, Host check), every CLI command, end-to-end
tests with the harness and the owner's samples.

### Phase C: real network

1. VM and the owner's desktop on the LAN.
2. Over the internet, through a publicly reachable node.

### Phase D: UI (after the owner confirms Phase C)

A local web page served by the daemon: library, search with thumbnails, release page (versions, records, cover and
scans, log viewer with check results, ranking reasons, suggested corrections), downloads, follows and curators,
identity (follow link, devices).

### Phase E: private groups (right after the MVP)

## Acceptance checks (owner's view)

Run on the owner's samples, not only on fixtures. The main session runs these itself before reporting a phase done.

1. **Same audio**: every sample track, as it sits in its ZIP, unpacked, renamed, moved, retagged (metaflac and a
   GUI-style rewrite with padding changes), re-encoded at `-0` and `-8`, converted to WavPack and back, keeps its
   `pcm_id`. Log CRCs match the computed CRC32 for every track of every CD sample.
2. **Orphan**: node 2 holds a retagged, renamed copy of a sample with its log, cue and scans deleted; `szn whois` on
   a track shows the original record from node 1 (an unknown signer) with its log and check results; node 1 being
   offline still works when node 2 follows a key that holds node 1's feed.
3. **Swarm**: node 3 downloads a release from node 1 (the original ZIP) and node 2 (WavPack copy) at once; the result
   verifies, the log CRCs match the new files, and the folder (or ZIP) has the original folder name, file names,
   `Scans/`, log, cue, playlist, tags in the original order and the embedded cover.
4. **Partial seeding**: node 4 starts downloading while node 3 is still downloading, and gets pieces from node 3.
5. **Curator**: node 3 follows a curator node that trusts node 1 and blocks node 5; node 3 sees node 1's releases in
   search and not node 5's; a `bad_rip` note reorders versions; a `metadata` note shows on the release page and fixes
   tags only with `--apply-corrections`; supersede and retract hide old records; with two curators disagreeing, the
   priority order decides.
6. **Digital**: each Bandcamp sample imports with store and original hashes; a second import of the same ZIP from
   another trusted key shows as corroboration; the 24-bit samples keep 24 bits.
7. **Image rips**: an image + cue fixture matches the same release ripped as tracks, and `--layout image` rebuilds an
   image whose log range CRC matches.
8. **Devices**: one identity on two nodes publishes from both; revoking one device drops its later entries and keeps
   the listed ones.
9. **Search**: Japanese titles from the samples are found by 2-character and longer queries, in hiragana or
   katakana, full-width or half-width, and by romanised title.

## Open questions for the owner (not blocking Phase A)

- Publicly reachable node for Phase C: a small VPS, or a port forward to the VM.
- Licence for the repository.
