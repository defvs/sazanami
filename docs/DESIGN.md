# Sazanami design

What was decided and why. Exact byte formats are in [SPEC.md](SPEC.md); the MVP plan is in [PLAN.md](PLAN.md).

## Goal

A peer-to-peer network for sharing music libraries, built for ripped and purchased doujin music. A user points the app
at their music folders (plain folders or the ZIPs the scene passes around). Tracks are shared even after renames,
moves, tag edits and re-encodes, and each release keeps its provenance: who ripped it, how, and the original log, cue,
tags, cover and scans, even after the user deleted or changed them.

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
- BLAKE3 is a Merkle tree inside, so the same hash verifies any piece of a track during transfer (bao).
- CD tracks also carry the CRC32 used by EAC/XLD logs and the AccurateRip v1/v2 CRCs. These link our data to logs
  and to the AccurateRip and CTDB databases.
- Each track in a record also carries the size and BLAKE3 of the **original file** as imported. For digital purchases
  that is the store's file; for rips, the ripper's file. It enables corroboration (two buyers with identical files)
  and, later, byte-exact rebuilds.
- Lossy files (MP3, AAC) are out of the MVP. Later: a hash of the audio frames with tags stripped.
- Float PCM is rejected in v1.

## Releases, versions, album groups

- A **release record** describes one rip or one purchase: kind (`cd` or `digital`), discs, tracks (`pcm_id` each),
  every other file of the release (log, cue, playlists, cover, scans) as content-addressed blobs with their relative
  paths, the original tags, and claimed metadata.
- A **version** is a list of track `pcm_id`s. Two records with the same audio share a version, with no merging step.
  `version_id` = hash of the ordered track list.
- An **album group** is computed locally: records join a group when they share a TOC, a MusicBrainz or VGMdb ID, a
  catalog number, any `pcm_id`, or a followed curator's `same_release` note.

```
Album X  (one group)
├── Version A  (A1…A10)
│    ├── Alice: CD, EAC log 100%, AccurateRip match
│    └── Bob:   CD, XLD log, AccurateRip match
├── Version C  (C1…C10)
│    └── Carol: CD, wrong offset, no AccurateRip match
└── Version H  (H1…H11)
     └── Erin:  digital (BOOTH 24/48), bonus track
```

A CD rip and a 16/44 download of the same master rarely have identical PCM (different track boundaries and offsets),
so they are usually separate versions in one group. Offset-tolerant matching (as CTDB does) comes later.

## Rip records and verification

Records point at tracks by `pcm_id`. A user with a renamed, retagged track and no log asks "which records mention
this `pcm_id`?" and gets the whole release back: log, cue, tags, cover, scans.

No record field is trusted as "100%". Each client checks:

1. **Log score**: parse the log (EAC in English and Japanese, XLD; more later) and score it with rules modelled on
   the community log checkers. The result is a score plus the list of deductions.
2. **Binding**: the log's per-track CRC (or range CRC for image rips) equals the CRC32 of the actual PCM. This proves
   the log belongs to these tracks.
3. **TOC**: the TOC in the log equals the record's TOC.
4. **AccurateRip** (optional, on by default): look the TOC up and compare v1/v2 CRCs. Independent confirmation.

Limit: EAC and XLD log signatures have been reverse-engineered, so a forged log with correct CRCs is possible. The
defences are the AccurateRip match and independent trusted rips with the same PCM. Signature checks are informational.

**Digital releases** have no log. Their evidence: the store and URL, the original file hashes (when the importer says
the files are as downloaded), and corroboration by trusted buyers.

**Fake lossless** (a lossy file converted to FLAC): a simple spectral check warns at import and after download. It
matters most for digital releases.

## Tags and artwork

- At import, the app takes a **tags snapshot** of every audio file: all tags in their original order, the vendor
  string, and embedded pictures (stored once each as blobs, by hash; the CD samples embed the same image as
  `Cover.jpg`).
- Every non-audio file of the release is kept with its **relative path**: `Cover.jpg`, `Scans/Back.jpg`, the `.m3u`,
  the log and cue. The release's original folder name is kept too.
- A download rebuilds the release as it was published: same folder name and layout, same file names, same tags in
  the same order, same embedded pictures, same scans. Optionally as a ZIP, the way the scene shares releases.
- Corrections from followed curators (`metadata` notes) are not applied by default. A setting applies them on top of
  the original tags. The release page always shows them.
- The importer also makes a small **thumbnail** (about 15 KB) from the cover for search results and lists.
- The importer sees the tags snapshot before signing, in case tags hold anything private.
- Files are never byte-identical to the original (the audio is re-encoded); the audio, tags, pictures and every
  other file are. Byte-exact rebuilds (re-encoding with the same libFLAC version and settings, checked against the
  original file hash) come later; they would also allow cross-seeding the scene's torrents.

## Identity

- An identity is a **root key** (ed25519). Its public key is the ID. It is kept offline; it only signs device keys
  and revocations.
- Each computer has its own **device key**, signed by the root key. Device keys sign entries. One identity can run on
  several computers at once without conflicts.
- A lost or stolen computer: the root key revokes that device key, listing which of its entries stay valid. Losing
  the root key loses the identity (followers must follow a new one).
- The **username** is a label in the profile, not unique. The app always shows it with something that pins the key:
  a short fingerprint, "followed by N you follow", or a verified domain.
- **Follow links** carry the key. Curators post them where their community knows them.
- **Domain check**: a profile may name a domain; the app fetches `https://<domain>/.well-known/sazanami.json` and
  shows "✓ domain" when it lists the key.
- **Nicknames**: the user can rename any key locally.
- The network (libp2p) node key is separate from both, so transport and identity can change independently.

## Trust and curators

- A **curator** is any key whose trust entries people choose to apply. Following a key copies its feed and applies
  its trust lists and notes.
- Curator entries: `trust` (optionally by topic), `untrust`, `block`, `unblock`, and notes: `preferred`, `bad_rip`,
  `metadata` (corrections), `same_release`, `duplicate`, `comment`.
- **Trusted set** = keys I follow + keys trusted by keys I follow (one level), minus blocked keys. A block from a
  followed curator wins over another curator's trust; my own direct follow wins over any curator's block.
- The user orders the keys they follow; when two disagree (metadata corrections, preferred versions), the higher one
  wins.
- No global reputation: anyone can make keys, so reputation would be gamed. Trust is always local.
- **Unknown signers count for nothing in ranking.** Anyone can make 100 keys to fake agreement. They are shown, marked
  unknown.
- **Log stealing** (re-signing someone else's log): the same log blob under two keys shows the trusted or
  first-seen signer. Cannot be fully prevented without timestamps.

### Ranking versions

Default order, with the reasons shown to the user:

1. A followed curator's `bad_rip` note sends a version to the bottom, flagged.
2. A followed curator's `preferred` note sends it to the top.
3. Verified accurate (AccurateRip match on all tracks, or a bound log scoring 100).
4. Number of distinct trusted signers.
5. Best log score.

## Superseding and retracting

- Only the author can replace their own record: a new record with `supersedes: <old entry>` (fix a typo, add scans).
  Apps hide the old one.
- `retract` hides one of the author's own entries.
- Nobody can change or delete another key's records. "A better rip exists" is ranking, not superseding.

## Distribution

- Each identity publishes **standalone signed entries**, not a chain. Each entry is valid on its own, so it can be
  passed along alone (orphan lookups) and two devices can post at once.
- Following a key = replicating its entries. Peers compare what they hold with **set reconciliation** (Negentropy)
  and send only the difference. Anyone can relay entries; every entry is checked on arrival.
- Logs, cues, tags snapshots and thumbnails travel **with** the entries (small: about 20 KB per release), so a
  release's provenance survives as long as anyone holds the feed. Covers at full size and scans are fetched on demand.
- **The DHT only holds pointers** (libp2p Kademlia provider records): who serves a version's audio, who holds records
  mentioning a `pcm_id` or TOC, who holds a given feed. It cannot search text.
- **Orphan lookups** go: local database first (most records arrive with followed feeds), then connected peers (they
  search the feeds they hold), then DHT pointers (announced by authors and by always-on mirror nodes).
- **Search is local**: SQLite full-text search over the replicated records, with trigram indexing and normalisation
  (full-width/half-width, hiragana/katakana) so Japanese works; queries under 3 characters fall back to a substring
  scan. Romanised title fields help Latin-script queries. A public search website
  stays possible but is not needed.
- **Growth** is capped by the number of releases that exist: about 20 KB per release with logs and thumbnails, so
  100k releases come to about 2 GB (0.7 GB without thumbnails, which is a setting).
- **Spam** never reaches the disk: only followed feeds are replicated. Records from unknown keys arrive only when the
  user looks up a track they own, and are shown as unknown.

## Bootstrap and reachability

- Known peers are remembered between restarts.
- New nodes also find each other through BitTorrent's mainline DHT (millions of nodes): publicly reachable Sazanami
  nodes announce under a fixed key; a new node looks it up and dials those addresses.
- A short list of bootstrap addresses ships with the app as a last resort; none of them is required.
- Publicly reachable nodes act as relays for hole punching, so there is no central relay to take down.

## Transfer

- Tracks are split into fixed **pieces** of 1 MiB of canonical PCM. A download first fetches the track's hash tree
  (outboard, about 0.4 % of the PCM size) and checks it against `pcm_id`, then fetches pieces from several peers.
- The sender decodes its own file (any format, inside a ZIP or not), encodes the frames covering the piece as a small
  FLAC stream and sends it. The receiver decodes, cuts the exact piece, and checks it against the hash tree.
- So peers with FLAC -8, FLAC -5, WavPack or TAK share one swarm.
- **Downloaders upload too**: a verified piece is offered to others at once, like BitTorrent. A new release spreads
  from one ripper to a hundred downloaders without the ripper uploading a hundred copies.
- A peer announces a version when it holds **any** of its tracks; "have" maps say which pieces it can serve. A
  downloader looks up every version that contains the tracks it wants, so a CD version and a digital version that
  share tracks share a swarm.
- Peers that send data failing verification are dropped. Upload speed limits and upload slots are settings.

## Library

- Library folders are added with an explicit choice: shared or not shared.
- ZIP files are read like folders: audio inside (stored or deflated) is hashed and served without unpacking. Entry
  names without the UTF-8 flag are decoded by detection (CP932 is common).
- Decode every supported file, hash the PCM. Cache by (device, inode, size, mtime), and by "hash of the raw audio
  bytes → `pcm_id`" so a tag edit needs no decode.
- Image rips: a single file plus a cue (separate or embedded) is split virtually into tracks; each track is
  (file, first frame, frame count).
- Watch library folders for changes; never write to the user's files.
- Rip folders and ZIPs (audio plus log/cue) and store downloads are offered for import: the user signs a record for
  them (signer vs. claimed ripper).

## Security

- Paths from records (folder names, relative paths, file names) are cleaned before writing: no absolute paths, no
  `..`, no control characters. Downloads never write outside the download folder.
- The local API listens on 127.0.0.1 only, needs a token in a header, checks the Host header (DNS rebinding) and
  sends no CORS headers, so web pages in the user's browser cannot call it.
- Data from peers is decoded only by pure-Rust code (symphonia for FLAC). ffmpeg only ever reads the user's own
  files.
- Message sizes, request counts per peer and decoded sizes are capped.

## Privacy and private groups (right after the MVP)

- On the public network, anyone holding the records can derive the DHT keys and list the IPs serving a release, as
  with BitTorrent.
- Next after the MVP: private groups with a group secret, member certificates, hidden DHT keys (`HMAC(secret, id)`),
  encrypted records, one node key per group, and a friend-to-friend mode. Sharing is per library folder and per
  group, so a track fetched in a private group is never announced publicly.

## Gotchas

- **Gaps**: "append to previous", "leave out" and HTOA give different per-track PCM for the same disc. The standard
  split is at TOC index 01 (what AccurateRip uses); HTOA is track 0. Records for other splits still work, they are just
  a different version. Alias hashes for other splits come later.
- **Wrong offset or another pressing**: different PCM, correctly a different version.
- **Encodings**: EAC logs are UTF-16LE (old ones may be Shift-JIS); cue sheets are often Shift-JIS or lossy ANSI
  (the samples' cues replace Japanese characters); ZIP entry names may be CP932. Detect, keep the original bytes as
  the blob, and prefer tags over the cue for titles.
- **Hi-res digital**: no TOC, no log; grouped by IDs, catalog number, or curator notes.
- **TAK/APE/TTA**: decoded through ffmpeg (bit-exact for lossless codecs; the log CRCs prove it).

## Stack

- **Rust** for everything.
- **libp2p** (rust-libp2p): Kademlia provider records ("who has X") built in, QUIC + TCP, Noise, relay, hole punching
  (DCUtR), AutoNAT, UPnP, mDNS, request-response. Chosen over iroh because iroh has no built-in "who has X" DHT. Our
  own Kademlia protocol name.
- **mainline** (BitTorrent DHT client) for bootstrap rendezvous only.
- **negentropy** for set reconciliation of entries.
- **blake3** and **bao-tree** for hashes and verified pieces.
- **symphonia** for FLAC, WAV, AIFF, ALAC; **ffmpeg** subprocess for TAK, APE, WavPack, TTA (local files only).
- **flacenc** for FLAC output (pure Rust), **lofty** for tags, **zip** for ZIP reading and writing, **image** for
  thumbnails.
- **ed25519-dalek** for signatures, **ciborium** for deterministic CBOR.
- **SQLite** (rusqlite, bundled, FTS5 with trigram) for the library, entries and search.
- **axum** for the daemon's local HTTP API; the UI is a local web page served by the daemon.
- **encoding_rs** and **chardetng** for log, cue and ZIP name encodings.

## Prior art

Soulseek (folder sharing, no content IDs), AccurateRip and CTDB (PCM checksums, no transfer), BitTorrent (pieces,
partial seeding; v2 per-file Merkle roots, but over file bytes), Hypercore and Secure Scuttlebutt (signed feeds),
Nostr (keys as identity, standalone events, Negentropy sync, NIP-05 domain handles), IPFS (Kademlia provider records).
