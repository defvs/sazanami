# Sazanami spec v1

Exact formats that every implementation must agree on. Why each choice was made: [DESIGN.md](DESIGN.md).
Anything marked **(verify)** must be checked against real logs or reference implementations before it is frozen;
record the result here.

## 1. Text encodings

- Hashes (`pcm_id`, `version_id`, `toc_id`, `entry_id`, blob hashes): 32 bytes, lowercase hex in text. The CLI accepts
  any unique prefix of 8+ hex characters.
- Identity (root) keys: `szn1` + base32 (RFC 4648 alphabet, lowercase, no padding) of the 32-byte ed25519 public key.
  Fingerprint shown to users: the first 8 characters after `szn1`. Device keys are shown the same way with `szd1`.
- Follow link: `sazanami://follow/<key>`; the CLI also accepts a bare key.

## 2. Canonical PCM and `pcm_id`

The canonical stream `S` of a track is a 16-byte header followed by the samples:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | ASCII `SZP1` |
| 4 | 4 | sample rate, u32 LE |
| 8 | 2 | bits per sample, u16 LE (8, 16, 24 or 32; the source's real bit depth) |
| 10 | 2 | channels, u16 LE (source channel order) |
| 12 | 4 | reserved, 0 |

Samples: interleaved frames; each sample is signed two's complement, little-endian, in `ceil(bits/8)` bytes
(unsigned 8-bit WAV is converted to signed). Float PCM is rejected.

`pcm_id = BLAKE3(S)`.

**Frame size** = channels × ceil(bits/8) bytes. A CD track (44100 Hz, 16-bit, stereo) has 4-byte frames; 588 frames
make one CD sector.

## 3. CD values

- **TOC**: the list of all tracks on the disc, in order, each `{n, lba, audio: bool}`, plus the lead-out LBA. LBAs
  exclude the 150-sector lead-in (track 1 usually starts at 0). Data tracks are listed (enhanced CDs).
- `toc_id = BLAKE3("SZT1" || u8 track_count || for each track: u8 n, u32 LE lba, u8 audio || u32 LE leadout)`.
- Derived IDs (for lookups only): MusicBrainz DiscID, AccurateRip disc IDs (id1, id2, CDDB ID), CTDB TOC string.
  **(verify)** against MusicBrainz and AccurateRip reference code, with data tracks.
- **Track boundaries**: track n spans from its index 01 to the next track's index 01 (gaps appended to the previous
  track). Audio before track 1 index 01, if present, is track 0 (HTOA).
- **crc32**: CRC-32 (IEEE 802.3) over the track's sample bytes (S without its header): EAC "Copy CRC" with null
  samples included, XLD "CRC32 hash". **crc32_skip_zero**: the same with all-zero samples skipped: XLD "CRC32 hash
  (skip zero)". **(verify)** exact zero-skipping unit (sample vs frame) against real logs.
- **ar1, ar2**: AccurateRip v1 and v2 CRCs per track, with the usual skip of the first 5 sectors (minus one frame) of
  the first track and the last 5 sectors of the last track. **(verify)** against CUETools / whipper.
- **Image rips**: the log's range CRC is over the whole image's sample bytes; per-track values are computed from the
  slices defined by the cue.

## 4. Version, blob and piece IDs

- `version_id = BLAKE3("SZV1" || u32 LE track_count || pcm_id…)`, tracks ordered by (disc, track number), including
  track 0 when present.
- Blob hash = BLAKE3 of the blob's bytes. Blobs (logs, cues, playlists, pictures, scans, tags snapshots, thumbnails)
  are stored exactly as found or made, never re-encoded.
- **Pieces**: piece k of a track is bytes `[k × 2^20, (k+1) × 2^20)` of S (the last one shorter; piece 0 includes the
  header). Blobs over 1 MiB use the same piece grid over their bytes.
- **Outboard**: the bao-tree outboard of S (or of a blob) with 16 KiB blocks. **(verify)** and record the exact
  bao-tree outboard layout used, so implementations agree.

## 5. Keys, entries, feeds

### Keys

- **Root key**: the identity. Signs only `device` and `revoke` entries.
- **Device key**: one per computer; signs every other entry. Valid when a `device` entry from the root authorises it
  and no `revoke` entry revokes it.

### Encoding

Entries are **deterministic CBOR** (RFC 8949 §4.2.1): definite lengths, shortest integer forms, map keys sorted
bytewise by their encoding, no floats, no tags. Text keys. Unknown keys are kept and ignored (forward compatibility).
Maximum entry size: 64 KiB.

```
entry = {
  "v":      1,
  "author": bstr(32),          ; root key (the identity)
  "signer": bstr(32),          ; root key or device key
  "ts":     uint,              ; signer's clock, Unix ms (claimed, not trusted)
  "type":   tstr,
  "body":   map
}
```

- Signature: ed25519 (RFC 8032, strict verification) by `signer` over `"SZE1" || entry_bytes`.
- On the wire and on disk: CBOR array `[entry_bytes: bstr, sig: bstr(64)]`.
- `entry_id = BLAKE3(entry_bytes)`.
- Whenever an entry signed by a device key is sent, the `device` entry authorising it is sent along (once per batch).
- Entries are standalone: no sequence numbers, no chain. "Latest" means highest `(ts, entry_id)`.

### Entry types

**`device`** (signed by the root) `{ "key": bstr(32), "label"?: tstr }`

**`revoke`** (signed by the root) `{ "key": bstr(32), "keep"?: blob_hash }`
Entries signed by the revoked device key are dropped, except those whose IDs are listed in the `keep` blob (a CBOR
array of entry IDs, made by one of the identity's remaining devices).

**`profile`** (latest wins) `{ "name": tstr, "about"?: tstr, "domain"?: tstr, "avatar"?: blob_hash }`

**`release`**
```
{
  "kind": "cd" / "digital",
  "folder": tstr,                              ; original release folder (or ZIP name without .zip)
  "title": tstr, "artist": tstr,               ; artist = circle for doujin
  "title_latin"?: tstr, "artist_latin"?: tstr, ; romanised forms for search
  "catalog"?: tstr, "event"?: tstr, "date"?: tstr, "label"?: tstr,
  "ids"?: { "mb_release"?: tstr, "mb_release_group"?: tstr, "vgmdb"?: tstr },
  "claimed_ripper"?: tstr, "comment"?: tstr,
  "digital"?: { "store": tstr, "url"?: tstr, "as_downloaded": bool },
  "discs": [ {
      "n": uint,
      "cd"?: { "toc": [ { "n": uint, "lba": uint, "audio": bool } ], "leadout": uint,
               "layout": "tracks" / "image", "software"?: tstr, "drive"?: tstr,
               "read_offset"?: int, "gap_mode"?: tstr },
      "tracks": [ { "n": uint, "pcm_id": bstr(32), "rate": uint, "bits": uint, "channels": uint,
                    "frames": uint, "title"?: tstr, "artist"?: tstr,
                    "path"?: tstr,                       ; relative path in the release
                    "orig"?: { "size": uint, "blake3": bstr(32) },   ; original file as imported
                    "crc32"?: uint, "crc32_skip_zero"?: uint, "ar1"?: uint, "ar2"?: uint } ]
  } ],
  "files": [ { "path": tstr,                             ; relative, "/" separators
               "role": "log" / "cue" / "playlist" / "cover" / "scan" / "booklet" / "tags" / "thumb" / "other",
               "disc"?: uint, "blob": bstr(32), "size": uint } ],
  "supersedes"?: bstr(32)                      ; entry_id of an older release by the same author
}
```
- `as_downloaded` is true only when the importer says the files are exactly as the store sent them.
- For image rips, `path` on each track names the image file; the cue gives the slices.
- The `tags` file (one per release, path empty) is a CBOR blob:
  `{ "tracks": [ { "path": tstr, "vendor": tstr, "comments": [[key, value]…], "pictures": [ { "type": uint,
  "mime": tstr, "desc": tstr, "width": uint, "height": uint, "depth": uint, "colors": uint, "blob": bstr(32) } ] } ] }`
  with comments in their original order. Non-FLAC sources map their tags to Vorbis comment names.
- The `thumb` file (path empty) is a JPEG of at most 256 px on its longest side, made from the cover.

**`trust`** `{ "key": bstr(32), "topics"?: [tstr], "note"?: tstr }`
**`untrust`** `{ "key": bstr(32) }`
**`block`** `{ "key": bstr(32), "reason"?: tstr }`
**`unblock`** `{ "key": bstr(32) }`

**`note`**
```
{ "target": { "entry": bstr(32) } / { "version": bstr(32) } / { "track": bstr(32) } / { "toc": bstr(32) },
  "kind": "preferred" / "bad_rip" / "metadata" / "same_release" / "duplicate" / "comment",
  "text"?: tstr,
  "fields"?: { tstr => tstr },     ; for "metadata": corrected title, artist, catalog… (album or per track)
  "other"?: target }               ; for "same_release" and "duplicate"
```

**`retract`** `{ "entry": bstr(32) }` (entries of the same author only)

## 6. Trust computation (local)

- `followed` = keys the user follows, in the user's priority order (local setting, not published).
- `blocked` = the user's own blocks ∪ active `block` entries of followed keys, minus keys the user follows directly.
- `trusted` = (`followed` ∪ keys with an active `trust` from a followed key) − `blocked`.
- "Active" = the latest `trust`/`untrust` (or `block`/`unblock`) entry for that key from that author, not retracted.
- One level only: trusts made by trusted-but-not-followed keys are not applied.
- `follow <key> --topic t` applies only that key's trusts that carry topic `t`.
- Conflicting notes (metadata, preferred) from followed keys: the higher key in the priority order wins.
- Replicated feeds = `followed` ∪ `trusted`.
- Ranking counts trusted signers only; unknown signers are listed but never raise a version.

## 7. DHT and bootstrap

libp2p Kademlia, protocol `/szn/kad/1`. Provider record keys are `BLAKE3(namespace || id)`:

| Namespace | id | Providers are peers that… |
|---|---|---|
| `szn/v1/version` | version_id | hold any track of that version in a shared folder |
| `szn/v1/recs` | pcm_id | hold records mentioning that track: authors, and nodes in mirror mode |
| `szn/v1/toc` | toc_id | hold records with that TOC: authors, and nodes in mirror mode |
| `szn/v1/feed` | author key | hold that feed |

Single orphan tracks are not announced in v1.

**Bootstrap**, in order: the peer cache from earlier runs; BitTorrent mainline DHT `get_peers` on infohash
`BLAKE3("szn/v1/bootstrap")[0..20]` (publicly reachable nodes announce there; joiners dial the addresses without a
known peer ID); the built-in address list. Publicly reachable nodes run a libp2p relay server.

## 8. Peer protocols

libp2p request-response, CBOR messages, one protocol per concern. Field names are fixed in `szn-net`; semantics:

- **`/szn/feed/1`**: Negentropy set reconciliation over `(ts, entry_id)` for a set of authors; then `Get {entry_ids}`
  → entries (with the `device` entries they need) and the small blobs they reference (`log`, `cue`, `playlist`,
  `tags`, `thumb`).
- **`/szn/recs/1`**: `Find {pcm_ids | toc_ids}` → entries (any author) that mention them, with device entries.
- **`/szn/have/1`**: `Have {pcm_ids}` → per track: complete, or a bitmap of the pieces the peer can serve.
- **`/szn/audio/1`**: `Outboard {pcm_id}` → the outboard (the receiver checks it against `pcm_id`, with the length
  from the record); `Piece {pcm_id, k}` → a complete FLAC stream holding the whole frames that cover piece k. The
  receiver decodes it, cuts piece k's exact bytes from the decoded S, and checks them against the outboard.
- **`/szn/blob/1`**: `Get {hash}` → bytes (≤ 1 MiB, checked against the hash); larger blobs use `Outboard` and
  `Piece` with raw bytes.
- Downloaders serve verified pieces from their download store at once (stored as the FLAC pieces received, served
  without re-encoding), and from the finished files afterwards.
- A peer that sends data failing verification is dropped for the rest of the download.
- Limits: maximum message size, concurrent requests per peer, upload slots, upload rate (settings).

## 9. Local files and API

- Config: `$XDG_CONFIG_HOME/sazanami/config.toml`; data: `$XDG_DATA_HOME/sazanami/` (SQLite, device key, blobs,
  outboard cache, download store). Every command takes `--data-dir` for tests and multiple local nodes.
- `szn init` writes the root key to a separate file the user is told to move offline, and authorises a first device
  key. Key files are mode 0600.
- Downloads go to `<download dir>/<folder>/` (or `<folder>.zip`) with the release's relative paths, file names, tags
  snapshot (pictures re-embedded) and every file. When the record has no folder or paths: `<artist> - <title>
  [<catalog>]/NN. <title>.flac`. With "apply corrections" on, followed curators' `metadata` notes overwrite the
  matching tags.
- **Path rules** for anything taken from a record: relative only, `/` separators, no `..` or `.` components, no empty
  components, no NUL or control characters, at most 255 bytes per component; anything else is replaced or refused.
- **Local API**: HTTP on 127.0.0.1 only; every request needs the token from the data folder in an `Authorization`
  header; the Host header must be `127.0.0.1:<port>` or `localhost:<port>`; no CORS headers.
