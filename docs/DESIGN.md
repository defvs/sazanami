# Sazanami design

What was decided and why. Exact byte formats are in [SPEC.md](SPEC.md); the MVP plan is in [PLAN.md](PLAN.md).

## Goal

A peer-to-peer network for sharing music libraries, built for ripped and purchased doujin music. A user points the app
at their whole music folder. Tracks are shared even after renames, moves, tag edits and re-encodes, and each track
keeps its provenance: who ripped it, how, and the original log, cue and scans, even after the user deleted them.

BitTorrent fails here because it addresses file bytes: a tag edit changes the file, so the torrent dies.

## Three layers

1. **Audio**: the sound itself, identified by a hash of its decoded PCM. Facts only, no opinions.
2. **Records**: signed notes ("I ripped this disc, here is my log", "I bought this on Bandcamp"). Many per release.
   They are never edited; the set only grows.
3. **View**: what a user's app shows, computed locally from the records of the keys that user follows.

The database is not a table that everyone edits. It is a growing pile of signed notes, and each app sorts it.

## Audio identity

- `pcm_id` = BLAKE3 of the decoded PCM in a fixed layout, with a small format header (rate, bits, channels).
  It survives tags, renames, moves, compression level, and FLAC/WavPack/TAK/APE/WAV conversions.
- BLAKE3 is a Merkle tree inside, so the same hash verifies any byte range during transfer (bao). One hash covers
  identity and safe transfer.
- CD tracks also carry the CRC32 used by EAC/XLD logs and the AccurateRip v1/v2 CRCs. These link our data to logs
  and to the AccurateRip and CTDB databases.
- Lossy files (MP3, AAC) are out of the MVP. Later: a hash of the audio frames with tags stripped.
- Float PCM is rejected in v1.

## Releases, versions, album groups

- A **release record** describes one rip or one purchase: kind (`cd` or `digital`), discs, tracks (`pcm_id` each),
  files (log, cue, scans as content-addressed blobs), claimed metadata.
- A **version** is a list of track `pcm_id`s. Two records with the same audio share a version, with no merging step:
  the hashes match by themselves. `version_id` = hash of the ordered track list.
- An **album group** is computed locally: records join a group when they share a TOC, a MusicBrainz or VGMdb ID, a
  catalog number, any `pcm_id`, or a followed curator's `same_release` note.

```
Album X  (one group)
├── Version A  (A1…A10)
│    ├── Alice: CD, EAC log 100%, AccurateRip match
│    ├── Bob:   CD, XLD log, AccurateRip match
│    └── Dana:  digital (Bandcamp 16/44), same PCM as the CD
├── Version C  (C1…C10)
│    └── Carol: CD, wrong offset, no AccurateRip match
└── Version H  (H1…H10)
     └── Erin:  digital (BOOTH 24/48)
```

A CD rip and a 16/44 download are often the same master and can share a version. A hi-res download is always its
own version.

## Rip records and verification

Records point at tracks by `pcm_id`. A user with a renamed, retagged track and no log asks "which records mention
this `pcm_id`?" and gets the log back. Rebuilding the folder restores the log and cue; their CRCs still match because
they are computed from PCM, not file bytes.

No record field is trusted as "100%". Each client checks:

1. **Log score**: parse the log (EAC in English and Japanese, XLD; more later) and score it with rules modelled on
   the community log checkers (secure mode, accurate stream, cache defeat, C2, offset, gaps, test & copy, null
   samples…). The result is a score plus the list of deductions.
2. **Binding**: the log's per-track CRC (or range CRC for image rips) equals the CRC32 of the actual PCM. This proves
   the log belongs to these tracks.
3. **TOC**: the TOC in the log equals the record's TOC.
4. **AccurateRip** (optional, on by default): look the TOC up and compare v1/v2 CRCs. Independent confirmation.

Limit: EAC and XLD log signatures have been reverse-engineered, so a forged log with correct CRCs is possible. The
defences are the AccurateRip match and independent rips with the same PCM. Signature checks are informational.

**Digital releases** have no log. Their evidence: the store and URL, hashes of the original files as downloaded (when
the importer still has them untouched), and corroboration (independent buyers with the same PCM or the same original
file bytes).

## Identity

- Every user, ripper and curator is an **ed25519 keypair**. The public key is the ID; there is no account server.
- The **username** is a label in the profile, not unique. The app always shows it with something that pins the key:
  a short fingerprint, "followed by N you follow", or a verified domain.
- **Follow links** carry the key. Curators post them where their community knows them.
- **Domain check**: a profile may name a domain; the app fetches `https://<domain>/.well-known/sazanami.json` and
  shows "✓ domain" when it lists the key.
- **Nicknames**: the user can rename any key locally.
- **Backup key**: created with the identity, declared in the feed's first entry, meant to be moved offline. If the main
  key is lost or stolen, the backup key signs "my new key is K2" and followers switch.
- The network (libp2p) node key is separate from the identity key, so transport and identity can change independently.

## Trust and curators

- A **curator** is any key whose trust entries people choose to apply. Following a key copies its feed and applies
  its trust lists and notes.
- Curator entries: `trust` (optionally by topic), `untrust`, `block`, `unblock`, and notes: `preferred`, `bad_rip`,
  `metadata` (corrections), `same_release`, `duplicate`, `comment`.
- **Trusted set** = keys I follow + keys trusted by keys I follow (one level), minus blocked keys. A block from a
  followed curator wins over another curator's trust; my own direct follow wins over any curator's block.
- No global reputation: anyone can make keys, so reputation would be gamed. Trust is always local.
- **Corroboration**: several independent signers producing the same PCM is a strong signal even from untrusted keys.
- **Log stealing** (re-signing someone else's log): the same log blob under two keys shows the trusted or
  first-seen signer. Cannot be fully prevented without timestamps.

### Ranking versions

Default order, with the reasons shown to the user:

1. A followed curator's `bad_rip` note sends a version to the bottom, flagged.
2. A followed curator's `preferred` note sends it to the top.
3. Verified accurate (AccurateRip match on all tracks, or a bound log scoring 100).
4. Number of distinct trusted signers.
5. Best log score.
6. Number of untrusted signers.

## Superseding and retracting

- Only the author can replace their own record: a new record with `supersedes: <old entry>` (fix a typo, add scans).
  Apps hide the old one.
- `retract` hides one of the author's own entries.
- Nobody can change or delete another key's records. "A better rip exists" is ranking, not superseding.
- A **fork** (two different entries with the same author and sequence number) marks the author as misbehaving.

## Distribution

- Each key has an **append-only feed** of signed entries, hash-chained. Anyone can relay a feed; every entry is
  checked on arrival, so copies from strangers are safe. Authors can be offline.
- Following a key = replicating its feed. Sync is "send me entries after seq N".
- **The DHT only holds pointers** (libp2p Kademlia provider records): who serves a version's audio, who holds records
  mentioning a `pcm_id` or TOC, who holds a given feed. It cannot search text.
- **Search is local**: SQLite full-text search over the replicated records. A public search website stays possible
  but is not needed.
- **Growth** is capped by the number of discs that exist: the index part of a record is about 1 KB; logs, cues and
  scans are fetched on demand. Doujin alone stays under 1 GB for decades.
- **Spam** never reaches the disk: only followed feeds are replicated. Records from unknown keys arrive only when the
  user looks up a track they own, and are shown as unknown.

## Transfer

- Requests ask for audio, not file bytes: "frames X to Y of track `pcm_id`".
- The sender decodes its own file (any format), encodes that range as a small FLAC stream and sends it with a bao
  proof. The receiver decodes, checks the range against `pcm_id`, and stores it.
- So peers with FLAC -8, FLAC -5, WavPack or TAK share one swarm.
- Downloads spread ranges over several peers and drop peers that send bad data.
- The receiver writes its own files: FLAC, tags from the record (and followed curators' `metadata` notes), plus the
  original log, cue and scans. Image rips can be rebuilt as image + cue; track rips get the original file names.

## Library scanning

- Decode every supported file, hash the PCM. Cache by (device, inode, size, mtime).
- Also cache "hash of the raw audio bytes → `pcm_id`", so a tag edit (which leaves audio bytes unchanged) needs no
  decode.
- Image rips: a single file plus a cue (separate or embedded) is split virtually into tracks; each track is
  (file, first frame, frame count).
- Watch library folders for changes; never write to the user's files.
- Rip folders (audio plus log/cue) are offered for import: the user signs a record for them (signer vs. claimed
  ripper).

## Privacy and private groups (after the MVP)

- Like BitTorrent, a peer's IP is visible for every key it announces.
- Planned: private groups with a group secret, member certificates, hidden DHT keys (`HMAC(secret, id)`), encrypted
  records, one node key per group, and a friend-to-friend mode.
- Sharing must be per library folder and per group, so a track fetched in a private group is never announced publicly.

## Gotchas

- **Gaps**: "append to previous", "leave out" and HTOA give different per-track PCM for the same disc. The standard
  split is at TOC index 01 (what AccurateRip uses); HTOA is track 0. Records for other splits still work, they are just
  a different version. Alias hashes for other splits come later.
- **Wrong offset or another pressing**: different PCM, correctly a different version.
- **Encodings**: EAC logs are UTF-16LE (old ones may be Shift-JIS); cue sheets are often Shift-JIS. Detect, keep the
  original bytes as the blob.
- **Hi-res digital**: no TOC, no log; grouped by IDs, catalog number, or curator notes.
- **TAK/APE/TTA**: decoded through ffmpeg (bit-exact for lossless codecs; the log CRCs prove it).

## Stack

- **Rust** for everything.
- **libp2p** (rust-libp2p): Kademlia provider records ("who has X") built in, QUIC + TCP, Noise, relay, hole punching
  (DCUtR), AutoNAT, UPnP, mDNS, request-response. Chosen over iroh because iroh has no built-in "who has X" DHT; we
  would have had to write one. Our own Kademlia protocol name, own bootstrap nodes (they double as relays).
- **blake3** and **bao-tree** for hashes and verified ranges.
- **symphonia** for FLAC, WAV, AIFF, ALAC; **ffmpeg** subprocess for TAK, APE, WavPack, TTA.
- **flacenc** for FLAC output (pure Rust), **lofty** for tags.
- **ed25519-dalek** for signatures, **ciborium** for deterministic CBOR.
- **SQLite** (rusqlite, bundled, FTS5) for the library, feeds and search.
- **axum** for the daemon's local HTTP API; the UI is a local web page served by the daemon.
- **encoding_rs** and **chardetng** for log and cue encodings.

## Prior art

Soulseek (folder sharing, no content IDs), AccurateRip and CTDB (PCM checksums, no transfer), BitTorrent v2
(per-file Merkle roots, but over file bytes), Hypercore and Secure Scuttlebutt (signed append-only feeds), Nostr
(keys as identity, NIP-05 domain handles), IPFS (Kademlia provider records).
