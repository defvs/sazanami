# MVP plan

## Scope

The MVP is complete for one user story: rippers and buyers publish releases, curators vouch for them, other users
find, verify and download them, and orphan tracks get their provenance back. CLI first; a simple UI once the owner
has confirmed the whole stack works from the CLI.

In:
- Audio: FLAC, WAV, AIFF, ALAC (symphonia); TAK, APE, WavPack, TTA (ffmpeg). Track rips and image + cue rips
  (separate or embedded cue). 16/44 CD and hi-res digital.
- CD rips: EAC (English and Japanese) and XLD logs, cue sheets (Shift-JIS and UTF-8/16), log scoring, CRC binding,
  AccurateRip lookup.
- Digital releases: store, URL, original file hashes, corroboration.
- Identity: keys, profile, follow links, domain check, backup key and rotation.
- Curators: trust/untrust/block/unblock (with topics), notes (preferred, bad_rip, metadata, same_release,
  duplicate, comment), supersede, retract, ranking with reasons.
- Library: scan, watch, caches, import of rip folders and digital folders, `whois` for any file.
- Network: libp2p swarm, Kademlia provider records, feed sync, record lookup by track/TOC, blob and audio range
  transfer from several peers, verified writes with tags, log, cue and scans.
- Local search (SQLite FTS5).
- Daemon with a local HTTP API; CLI on top; web UI on top of the same API (last).

Out (after the MVP): private groups and friend-to-friend, lossy formats, gap-split aliases, CTDB, MusicBrainz and
VGMdb lookups, Bloom filter exchange, spam limits beyond follow-only, Windows and macOS builds, log signature checks
(may slip in if cheap), announcing single orphan tracks.

## Repository layout

```
Cargo.toml            workspace
crates/szn-audio      decode, canonical PCM, pcm_id, CRC32, AccurateRip, FLAC encode, bao outboards
crates/szn-rip        cue and log parsing, encodings, log scoring, rip/digital folder detection, binding checks
crates/szn-model      keys, entries, CBOR, feeds, validation, forks, rotation, record types
crates/szn-store      SQLite: library index, entries, blobs, FTS search, groups, trust, ranking
crates/szn-net        libp2p swarm, DHT keys, peer protocols, download scheduler
crates/szn-daemon     daemon, local HTTP API, later the web UI
crates/szn-cli        the `szn` binary
tools/                fixture generator, test harness scripts
docs/                 DESIGN.md, SPEC.md, PLAN.md
```

## CLI (target)

```
szn init                           create identity and backup key
szn daemon                         run the node
szn library add <dir> [--no-share] | list | remove | scan | status
szn import <dir> [--digital --store <s> --url <u> --originals]   sign a release record for a folder
szn import --candidates            rip and digital folders found in the library
szn whois <file>                   records for a file, log check results
szn search <text>
szn show <id>                      group, versions, records, ranking reasons
szn log <entry> [--disc n]         print a log with its check results
szn get <version|entry> [--to <dir>] [--layout tracks|image]
szn follow <link|key> [--topic t] | unfollow | following
szn profile set --name --about --domain
szn link                           my follow link
szn trust|untrust|block|unblock <key> [--topic t] [--reason r]
szn note <target> <kind> [--text] [--field k=v] [--other <target>]
szn retract <entry>
szn import <dir> --supersedes <entry>
szn rotate --backup-key <file>
szn status | peers
```

## Phases

### Phase A: four agents in parallel

Each agent works in its own worktree and crate, against the formats in SPEC.md. Shared types live in `szn-model`;
the main session creates the workspace skeleton and those types first so the agents compile against the same IDs.

- **A1 audio** (`szn-audio`, `tools/fixtures`): decoders, canonical PCM, pcm_id, CRC32 variants, AccurateRip v1/v2,
  image slicing by frame range, FLAC range encoding, bao outboards and range proofs, the "raw audio bytes hash" cache
  key. A fixture generator that writes synthetic rips (noise and tones; FLAC at several levels, WAV, WavPack; track and
  image layouts) with matching synthetic EAC and XLD logs.
- **A2 rip** (`szn-rip`): cue parser (separate and embedded, INDEX 00/01, HTOA), EAC and XLD log parsers (English,
  Japanese), encoding detection, log scoring with a deduction list, TOC extraction, binding checks against audio
  values, AccurateRip lookup client, folder classification (CD rip, digital purchase, plain album).
- **A3 model and store** (`szn-model`, `szn-store`): entry encoding, signing, feed validation, forks, rotation; the
  SQLite schema for library files, track locations, entries, blobs, follows; FTS search; album grouping; trust
  computation; ranking with reasons; supersede and retract.
- **A4 net** (`szn-net`): libp2p swarm with QUIC/TCP, Noise, Kademlia (`/szn/kad/1`), identify, mDNS, relay, DCUtR,
  AutoNAT, UPnP; the peer protocols in SPEC §8 against traits for the store and audio source; the multi-peer download
  scheduler; a local multi-node test harness (N nodes on localhost, one bootstrap).

### Phase B: integration (one or two agents)

`szn-daemon` and `szn-cli`: wire the crates, local HTTP API, every CLI command, end-to-end tests with the harness and
the owner's samples.

### Phase C: real network

1. VM and the owner's desktop on the LAN.
2. Over the internet, through a public bootstrap/relay node.

### Phase D: UI (after the owner confirms Phase C)

A local web page served by the daemon: library, search, release page (versions, records, log viewer with check
results, ranking reasons), downloads, follows and curators, identity (follow link, backup).

## Acceptance checks (owner's view)

Run on the owner's samples in `/workspace/sazanami/samples`, not only on fixtures. The main session runs these
itself before reporting a phase done.

1. **Same audio**: every sample, renamed, moved, retagged (metaflac and a GUI-style tag rewrite with padding
   changes), re-encoded at `-0` and `-8`, converted to WavPack and back, keeps its `pcm_id`. Log CRCs match the
   computed CRC32 for every track of every sample with a log.
2. **Orphan**: node 2 holds a retagged, renamed copy of a sample with its log deleted; `szn whois` on a track shows
   the original record from node 1 (an unknown signer) with its log and check results.
3. **Swarm**: node 3 downloads a release from node 1 (FLAC -8) and node 2 (WavPack) at once; the result verifies, the
   log CRCs match the new files, the folder holds the original log, cue and scans.
4. **Curator**: node 3 follows a curator node that trusts node 1 and blocks node 4; node 3 sees node 1's releases in
   search and not node 4's; a `bad_rip` note reorders versions; a `metadata` note fixes a title in downloaded tags;
   supersede and retract hide old records.
5. **Digital**: a digital sample imports with store and original hashes; a second import of the same purchase from
   another key shows as corroboration.
6. **Image rips**: an image + cue sample matches the same release ripped as tracks, and `--layout image` rebuilds an
   image whose log range CRC matches.
7. **Rotation**: after `szn rotate`, followers of the old key follow the new one.

## Open questions for the owner (not blocking Phase A)

- Public bootstrap/relay node for Phase C: a small VPS, or a port forward to the VM.
- Licence for the repository.
