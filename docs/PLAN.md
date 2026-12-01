# MVP plan

## Scope

The MVP is complete for one user story: rippers and buyers publish releases, curators vouch for them, other users
find, verify and download them as they were published, and orphan tracks get their provenance back. CLI first; a
simple UI once the owner has confirmed the whole stack works from the CLI. The public network is the default; private
groups come right after the MVP.

In:
- Audio: FLAC, WAV, AIFF, ALAC (symphonia); TAK, APE, WavPack, TTA (ffmpeg, local files only). 16-bit and 24-bit,
  mono or stereo; everything else rejected at import. Track rips and image + cue rips (separate or embedded cue). 16/44
  CD and hi-res digital. Folders and ZIPs (stored or deflated, CP932 entry names).
- CD rips: EAC (English and Japanese) and XLD logs, cue sheets (Shift-JIS, lossy ANSI, UTF-8/16), log scoring, CRC
  binding, AccurateRip lookup.
- Digital releases: store, URL, original file hashes, corroboration.
- Tags snapshot (raw comments and vendor, CUESHEET block), embedded pictures, every release file with its relative
  path, ZIP shape, thumbnails; downloads rebuild the release as a folder or ZIP; optional curator corrections.
- Import review: every file shown; paths, user names, e-mail addresses and URLs in logs and the tags snapshot
  highlighted; files can be dropped before signing.
- Identity: root key (optional passphrase), device keys with neutral default labels, revocation with keep lists,
  profile, follow links, bech32m keys and 80-bit fingerprints.
- Curators: trust/untrust/block/unblock, notes (preferred, bad_rip, metadata, same_release, comment), supersede,
  retract, priority order, album groups from strong links, ranking with reasons, feed quotas.
- Library: shared/not-shared folders, scan, watch plus periodic rescan, caches, import of rip folders, ZIPs and store
  downloads, `whois`.
- Network: libp2p swarm, Kademlia provider records with our own SQLite record store and an announce budget,
  bootstrap (peer cache and built-in list), relays on public nodes (optional data relay mode), IPv6, Negentropy feed
  sync with sessions, record lookup by track/TOC (local, peers, mirrors), pieces with outboards, partial seeding, peer
  exchange, several peers per download, upload limits, per-peer request limits.
- Downloads: resume after restart (persistent piece state), disk-space check, list and cancel, written files
  checked against `pcm_id`.
- Local search (SQLite FTS5 trigram, one normalisation for Japanese, Latin fields from folder names).
- Security: strict CBOR, entry validity rules, path rules, local API token with cookie login and Host check, pure-Rust
  decoding of peer data with panic isolation and size caps, fuzzed parsers.
- Daemon with a local HTTP API; CLI on top; web UI on top of the same API (last).

Right after the MVP: private groups and friend-to-friend.

Later:
- curator topics; the domain check; the fake-lossless warning; mainline DHT bootstrap (with a daily-rotating key);
  `duplicate` notes;
- node key rotation and private lookups;
- 8-bit, 20-bit, 32-bit, float and multichannel audio; lossy formats;
- gap-split aliases, offset-tolerant CD/digital matching;
- byte-exact rebuilds and torrent cross-seeding;
- CTDB, MusicBrainz and VGMdb lookups, Bloom filter exchange;
- our own Kademlia implementation (`/szn/kad/2`), batched providing;
- seek checkpoints for deflated ZIP members;
- Windows and macOS builds;
- log signature checks (may slip in if cheap);
- announcing single orphan tracks, tit-for-tat.

## Owner's samples

`/workspace/sazanami/samples/` (read-only, never committed), as the scene shares them, in ZIPs:
- `cd/`: 7 releases, per-track FLAC 16/44 (libFLAC 1.3.3), EAC 1.6 logs in English (UTF-16LE, with checksum, secure
  mode, gaps appended to previous, null samples used in CRCs), cue sheets with Japanese characters replaced by the
  ripper's ANSI code page and naming `.wav` files, `.m3u`, `Cover.jpg` (also embedded in every FLAC), `Scans/`. Each
  ZIP has one top folder named like the ZIP. Mixed stored and deflated ZIP members (48 of the 77 FLACs deflated).
  Folder names follow `[YYYY.MM.DD] [Circle] [CATALOG] Title`.
- `digital/`: 4 Bandcamp ZIPs, FLAC 16/44 and true 24/44 (libFLAC 1.4.2), store tags (`COMMENT=Visit
  https://….bandcamp.com`), embedded cover, `cover.png`, one with extra artwork PNGs. No top folder in the ZIPs.

Verified on the samples (SPEC §2–§3): CRC32 = EAC Copy CRC on all 77 tracks; AccurateRip v2 on all 34 tracks with AR
results; `S` without header = FLAC's MD5 input for 16-bit and 24-bit.

Not covered by the samples, so tests use synthetic or public fixtures: XLD logs, Japanese EAC logs, image + cue rips,
HTOA, mixed-mode and enhanced CDs, TAK/APE/WavPack, Shift-JIS cues, CP932 ZIP names, hi-res above 48 kHz, rejected
formats (20-bit FLAC, WavPack hybrid).

**Public log fixtures**: the OPS Logchecker repository (github.com/OPSnet/Logchecker, `tests/logs/`) has EAC logs in
several languages including Japanese, XLD and whipper logs, with expected parse results. The repository is released
under the Unlicense (public domain dedication). The logs are rip logs by third parties and may contain their folder
paths. A0 copies the ones needed, unchanged, to `tests/fixtures/logs/ops/` with a `NOTICE` naming the source
repository, the commit and the licence.

## Repository layout

```
Cargo.toml            workspace
crates/szn-audio      decode (files and ZIP members), canonical PCM, pcm_id, CRC32, AccurateRip, pieces,
                      outboards, FLAC encode and frame pass-through, materialised track cache, tags snapshot read
                      and re-embed, thumbnails, rebuild writer (folder or ZIP, track or image layout)
crates/szn-rip        cue and log parsing, encodings, log scoring, folder/ZIP classification, binding checks,
                      AccurateRip client, importer (folder or ZIP -> ReleaseDraft, import review data)
crates/szn-model      keys, entries, CBOR, validity rules, record types, path rules and name mapping
crates/szn-store      SQLite: library index, entries, blobs, FTS search, groups, trust, ranking, quotas
crates/szn-net        libp2p swarm, record store, bootstrap, DHT keys, peer protocols, download scheduler,
                      partial seeding, resume
crates/szn-daemon     daemon, local HTTP API, later the web UI
crates/szn-cli        the `szn` binary
tools/fixtures        synthetic rip generator
tools/vectors         reference script for the golden vectors (Python)
tests/vectors         golden vectors (SPEC Appendix A)
tests/fixtures        small synthetic audio, public logs
docs/                 DESIGN.md, SPEC.md, PLAN.md
```

## CLI (target)

```
szn init [--passphrase]            create root key (to move offline) and this device's key
szn device add|revoke|list         (add and revoke need the root key file; revoke --keep <entries…>)
szn daemon [--listen <addr>]       run the node
szn ui                             print a one-time login link for the web UI
szn library add <dir> --share|--no-share | list | remove | scan | status
szn import <dir|zip> [--digital --store <s> --url <u> --as-downloaded]   review, then sign a release record
szn import --candidates            rip folders, ZIPs and store downloads found in the library
szn whois <file>                   records for a file (or a file inside a ZIP), log check results
szn search <text>
szn show <id>                      group, versions, records, ranking reasons, "also on"
szn log <entry> [--disc n]         print a log with its check results
szn get <version|entry> [--record <entry>] [--to <dir>] [--zip] [--layout tracks|image] [--apply-corrections]
szn downloads [cancel <id>]        list downloads with progress, or cancel one
szn follow <link|key> | unfollow | following [--order <keys…>]
szn profile set --name --about --avatar
szn link                           my follow link
szn trust|untrust|block|unblock <key> [--reason r]
szn note <target> <kind> [--text] [--field K=v] [--other <target>]
szn retract <entry>
szn import <dir|zip> --supersedes <entry>
szn mirror on|off                  serve orphan lookups for every feed held, and announce the mirror key
szn status | peers
```

## Phases

### Phase A0: skeleton (one agent)

Before the parallel agents, one agent builds what they share:
- The Cargo workspace with every crate, compiling, with `cargo fmt`/`clippy`/`test` passing.
- Shared types and traits in `szn-model`, which the other crates implement or call:
  - the ID types and the error type;
  - `FileRef` (a file path, or a ZIP member with its raw name bytes);
  - `TrackAudioFacts {pcm_id, rate, bits, channels, frames, md5, crc32, crc32_skip_zero, ar1, ar2}`, with the AR
    values computed for a given first/last-audio-track position;
  - `PieceSource` (serve piece k of a track as `first_frame` + FLAC stream);
  - `EntryStore`, `BlobStore`, `OutboardStore`;
  - `ReleaseDraft` (what the importer hands to signing: record fields, files with roles, tags snapshot, review
    findings).
- The golden vectors of SPEC Appendix A in `tests/vectors/`, generated by an independent Python script in
  `tools/vectors/` (hashlib/blake3, zlib, a hand-written CBOR encoder, PyNaCl or `cryptography` for ed25519, a
  reference bech32m) and cross-checked against the Rust crates named in DESIGN (bao-tree for outboards). Any
  disagreement is resolved in SPEC before Phase A.
- The public log fixtures (see above).
- Done criteria for each Phase A package, written into this file on top of the common ones below.

Common done criteria for every Phase A package:
- the golden vectors that concern the crate pass;
- every SPEC rule the package owns has a test, including the cases that must be rejected;
- every parser of peer or file data in the crate (entry decoder, piece decoder, log and cue parsers, ZIP and tag
  readers) has a cargo-fuzz target that ran for 10 minutes without a crash;
- `cargo fmt`, `clippy` and `test` pass;
- SPEC questions found on the way are reported, not settled silently.

### Phase A: four agents in parallel

Each agent works in its own worktree and crate, against the formats in SPEC.md and the traits from A0. Every crate's
tests read the golden vectors.

- **A1 audio** (`szn-audio`, `tools/fixtures`):
  - decoders (files and ZIP members), canonical PCM with the bit rules of SPEC §2, pcm_id, embedded MD5 checks;
  - CRC32 variants, AccurateRip v1/v2, image slicing;
  - pieces (encoding and FLAC frame pass-through), outboards, the materialised track cache, the "raw audio bytes
    hash" cache key;
  - tags snapshot read (raw FLAC blocks; lofty for non-FLAC) and re-embed, thumbnails;
  - the **rebuild writer**: record + pieces + blobs → folder or ZIP (same shape), track or image layout, decode
    check of every written file.
  - A synthetic rip generator: noise and tones; FLAC at several levels, WAV, WavPack; track and image layouts; HTOA;
    a 20-bit FLAC and a WavPack hybrid for rejection tests. Synthetic EAC and XLD logs for these rips are made from
    the public fixture logs as templates, with CRCs filled in.
- **A2 rip** (`szn-rip`):
  - cue parser (separate and embedded, INDEX 00/01, HTOA, encodings);
  - EAC and XLD log parsers (English, Japanese), tested on the public fixture logs and the owner's logs read in place;
  - log scoring with a deduction list, TOC extraction, binding checks against audio values (including the null
    samples setting), AccurateRip lookup client;
  - folder and ZIP classification (CD rip, store download, plain album) with roles for every file;
  - the **importer**: folder or ZIP → `ReleaseDraft`, including the ZIP shape, scene folder name parsing,
    renumbering, name mapping and the import review findings.
- **A3 model and store** (`szn-model`, `szn-store`):
  - entry encoding with the strict CBOR check, signing, bech32m keys;
  - validity rules, clocks, keep lists;
  - path rules and name mapping (one function both A1 and A2 call);
  - the SQLite schema for library files (including ZIP members and raw names), track locations, entries (with
    policy-rejected ones), blobs (zstd), follows, the unknown-author cache;
  - FTS trigram search with the SPEC §11 normalisation;
  - album groups, trust computation with priority order and quotas, ranking with reasons, supersede and retract.
- **A4 net** (`szn-net`):
  - libp2p swarm with QUIC/TCP on IPv4 and IPv6, Noise, Kademlia (`/szn/kad/1`) with the SQLite record store and the
    announce budget, identify, mDNS, relay client and server (with the data relay setting), DCUtR, AutoNAT v2, UPnP;
  - bootstrap (peer cache and built-in list);
  - the peer protocols in SPEC §9 against the A0 traits, including Negentropy sessions, Find pagination and peer
    exchange, with the fixed limits;
  - the download scheduler with partial seeding, per-peer limits, upload limits, persistent piece state, resume,
    disk-space check and cancel;
  - a local multi-node test harness (N nodes on localhost).

### Phase B: integration (one or two agents)

`szn-daemon` and `szn-cli`: wire the crates, the local HTTP API (token, cookie login, Host check, `--listen`), every
CLI command including the import review and `downloads`, end-to-end tests with the harness and the owner's samples.

### Phase C: real network

1. VM and the owner's desktop on the LAN.
2. Over the internet, through a publicly reachable node.

### Phase D: UI (after the owner confirms Phase C)

A local web page served by the daemon: library, search with thumbnails, release page (versions, records, cover and
scans, log viewer with check results, ranking reasons, suggested corrections, "also on" links for shared tracks),
import review, downloads (progress, cancel), follows and curators, identity (follow link, devices). Short explanations
of "version", "record", "trusted" and "unknown" where they appear. A first-run view for a user who follows nobody yet:
their own library and orphan lookups first.

### Phase E: private groups (right after the MVP)

## Acceptance checks (owner's view)

Run on the owner's samples, not only on fixtures. The main session runs these itself before reporting a phase done.

1. **Same audio**: every sample track, as it sits in its ZIP, unpacked, renamed, moved, retagged (metaflac and a
   GUI-style rewrite with padding changes), re-encoded at `-0` and `-8`, converted to WavPack, WAV, AIFF and ALAC and
   back, keeps its `pcm_id`. The 24-bit samples give the same `pcm_id` as FLAC and as WavPack. Log CRCs match the
   computed CRC32 for every track of every CD sample. A 20-bit FLAC and a WavPack hybrid file are refused at import.
2. **Orphan**: node 2 holds a retagged, renamed copy of a sample with its log, cue and scans deleted; `szn whois` on
   a track shows the original record from node 1 (an unknown signer) with its log and check results, found through a
   mirror node; node 1 being offline still works when node 2 follows a key that holds node 1's feed.
3. **Swarm**: node 3 downloads a release from node 1 (the original ZIP) and node 2 (WavPack copy) at once; the result
   verifies, the log CRCs match the new files, and the folder (or ZIP, with or without a top folder as the original)
   has the original folder name, file names, `Scans/`, log, cue, playlist, tags in the original order with the
   original vendor string, and the embedded cover.
4. **Partial seeding**: node 4 starts downloading while node 3 is still downloading, finds node 3 through the DHT or
   peer exchange, and gets pieces from it.
5. **Curator**: node 3 follows a curator node that trusts node 1 and blocks node 5; node 3 sees node 1's releases in
   search and not node 5's; a `bad_rip` note reorders versions; a `metadata` note shows on the release page and fixes
   tags only with `--apply-corrections`; supersede and retract hide old records; with two curators disagreeing, the
   priority order decides. A best-of sharing a track with a sample album stays a separate album, with "also on".
6. **Digital**: each Bandcamp sample imports with store and original hashes; a second import of the same ZIP from
   another trusted key shows as corroboration; the 24-bit samples keep 24 bits; a ZIP rebuild has no top folder.
7. **Image rips**: an image + cue fixture matches the same release ripped as tracks, and `--layout image` rebuilds an
   image whose log range CRC matches.
8. **Devices**: one identity on two nodes publishes from both; revoking one device drops its later entries and keeps
   the listed ones; a retract signed by the revoked device changes nothing.
9. **Search**: Japanese titles from the samples are found by 2-character and longer queries, in hiragana or
   katakana, full-width or half-width, and by the Latin title from the folder name.
10. **Downloads**: a daemon killed mid-download resumes without fetching verified pieces again; a cancelled download
    leaves no files behind; a download larger than the free space is refused before it starts.
11. **Import review**: importing a sample shows every file, and highlights the ripper's path in the EAC log.

## Open questions for the owner (not blocking Phase A)

- Publicly reachable node for Phase C: a small VPS, or a port forward to the VM.
- Licence for the repository.
