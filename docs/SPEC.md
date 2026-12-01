# Sazanami spec v1

Exact formats that every implementation must agree on. Why each choice was made: [DESIGN.md](DESIGN.md).
Anything marked **(verify)** must be checked against real logs or reference implementations before it is frozen;
record the result here.

## 1. Text encodings

- Hashes (`pcm_id`, `version_id`, `toc_id`, `entry_id`, blob hashes): 32 bytes, lowercase hex in text. The CLI accepts
  any unique prefix of 8+ hex characters.
- Identity keys: `szn1` + base32 (RFC 4648 alphabet, lowercase, no padding) of the 32-byte ed25519 public key.
  Fingerprint shown to users: the first 8 characters after `szn1`.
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
  samples included, XLD "CRC32 hash". **crc32_skip_zero**: the same with all-zero frames skipped: XLD "CRC32 hash
  (skip zero)". **(verify)** exact zero-skipping unit (sample vs frame) against real logs.
- **ar1, ar2**: AccurateRip v1 and v2 CRCs per track, with the usual skip of the first 5 sectors (minus one frame) of
  the first track and the last 5 sectors of the last track. **(verify)** against CUETools / whipper.
- **Image rips**: the log's range CRC is over the whole image's sample bytes; per-track values are computed from the
  slices defined by the cue.

## 4. Version and blob IDs

- `version_id = BLAKE3("SZV1" || u32 LE track_count || pcm_id…)`, tracks ordered by (disc, track number), including
  track 0 when present.
- Blob hash = BLAKE3 of the blob's bytes. Blobs (logs, cues, scans, booklets) are stored exactly as found, never
  re-encoded.

## 5. Entries and feeds

### Encoding

Entries are **deterministic CBOR** (RFC 8949 §4.2.1): definite lengths, shortest integer forms, map keys sorted
bytewise by their encoding, no floats, no tags. Text keys. Unknown keys are kept and ignored (forward compatibility).
Maximum entry size: 64 KiB.

```
entry = {
  "v":      1,
  "author": bstr(32),          ; ed25519 public key
  "seq":    uint,              ; 1, 2, 3… with no gaps
  "prev":   bstr(32) / null,   ; entry_id of seq-1; null for seq 1
  "ts":     uint,              ; author's clock, Unix ms (claimed, not trusted)
  "type":   tstr,
  "body":   map
}
```

- Signature: ed25519 (RFC 8032, strict verification) over `"SZE1" || entry_bytes`.
- On the wire and on disk: CBOR array `[entry_bytes: bstr, sig: bstr(64)]`.
- `entry_id = BLAKE3(entry_bytes)`.

### Feed rules

- seq 1 must be a `profile` entry; its `backup_key` (if any) is fixed for the life of the feed.
- seq n > 1 must have `prev` = entry_id of seq n-1.
- Two valid entries with the same author and seq but different IDs = **fork**: the author is flagged, sync stops at
  the fork point, the user is warned.
- `ts` should not decrease within a feed (soft rule: flag, don't reject).

### Entry types

**`profile`** (any seq; the latest wins, except `backup_key`)
```
{ "name": tstr, "about"?: tstr, "domain"?: tstr, "avatar"?: blob_hash, "backup_key"?: bstr(32) (seq 1 only),
  "rotated_from"?: { "old": bstr(32), "sig": bstr(64) } }
```
`rotated_from.sig` = backup key of the old feed signing `"SZR1" || old_key || new_key`. A client that follows the old
key and sees a valid rotation follows the new key instead.

**`release`**
```
{
  "kind": "cd" / "digital",
  "title": tstr, "artist": tstr,              ; artist = circle for doujin
  "catalog"?: tstr, "event"?: tstr, "date"?: tstr, "label"?: tstr,
  "ids"?: { "mb_release"?: tstr, "mb_release_group"?: tstr, "vgmdb"?: tstr },
  "claimed_ripper"?: tstr, "comment"?: tstr,
  "digital"?: { "store": tstr, "url"?: tstr,
                "original_files"?: [ { "name": tstr, "size": uint, "blake3": bstr(32) } ] },
  "discs": [ {
      "n": uint,
      "cd"?: { "toc": [ { "n": uint, "lba": uint, "audio": bool } ], "leadout": uint,
               "layout": "tracks" / "image", "software"?: tstr, "drive"?: tstr,
               "read_offset"?: int, "gap_mode"?: tstr },
      "tracks": [ { "n": uint, "pcm_id": bstr(32), "rate": uint, "bits": uint, "channels": uint,
                    "frames": uint, "title"?: tstr, "artist"?: tstr, "file_name"?: tstr,
                    "crc32"?: uint, "crc32_skip_zero"?: uint, "ar1"?: uint, "ar2"?: uint } ],
      "files": [ { "name": tstr, "role": "log" / "cue" / "scan" / "booklet" / "cover" / "other",
                   "blob": bstr(32), "size": uint } ]
  } ],
  "supersedes"?: bstr(32)                      ; entry_id of an older release by the same author
}
```
`original_files` is only filled when the importer says the files are exactly as downloaded.

**`trust`** `{ "key": bstr(32), "topics"?: [tstr], "note"?: tstr }`
**`untrust`** `{ "key": bstr(32) }`
**`block`** `{ "key": bstr(32), "reason"?: tstr }`
**`unblock`** `{ "key": bstr(32) }`

**`note`**
```
{ "target": { "entry": bstr(32) } / { "version": bstr(32) } / { "track": bstr(32) } / { "toc": bstr(32) },
  "kind": "preferred" / "bad_rip" / "metadata" / "same_release" / "duplicate" / "comment",
  "text"?: tstr,
  "fields"?: { tstr => tstr },     ; for "metadata": corrected title, artist, catalog…
  "other"?: target }               ; for "same_release" and "duplicate"
```

**`retract`** `{ "entry": bstr(32) }` (own entries only)

## 6. Trust computation (local)

- `followed` = keys the user follows (local setting, not published).
- `blocked` = the user's own blocks ∪ active `block` entries of followed keys, minus keys the user follows directly.
- `trusted` = (`followed` ∪ keys with an active `trust` from a followed key) − `blocked`.
- "Active" = the latest `trust`/`untrust` (or `block`/`unblock`) entry for that key in that feed, not retracted.
- One level only: trusts made by trusted-but-not-followed keys are not applied.
- `follow <key> --topic t` applies only that key's trusts that carry topic `t`.
- Replicated feeds = `followed` ∪ `trusted`.

## 7. DHT keys

libp2p Kademlia, protocol `/szn/kad/1`. Provider record keys are `BLAKE3(namespace || id)`:

| Namespace | id | Providers are peers that… |
|---|---|---|
| `szn/v1/version` | version_id | serve the audio of that version |
| `szn/v1/recs` | pcm_id | hold records mentioning that track (authors always; mirrors optional) |
| `szn/v1/toc` | toc_id | hold records with that TOC |
| `szn/v1/feed` | author key | hold that feed |
| `szn/v1/rotate` | old author key | hold a feed whose profile rotated from that key |

A peer announces versions it can serve in full from shared library folders, and the `recs`/`toc`/`feed` keys of
feeds it holds. Single orphan tracks are not announced in v1.

## 8. Peer protocols

libp2p request-response, CBOR messages, one protocol per concern. Field names are fixed in `szn-net`; semantics:

- **`/szn/feed/1`**: `Heads {authors}` → latest `{author, seq, entry_id}` per author;
  `Entries {author, from_seq, limit}` → entries in order.
- **`/szn/recs/1`**: `Find {pcm_ids | toc_ids}` → entries (any author) that mention them.
- **`/szn/have/1`**: `Have {pcm_ids}` → bitmap of tracks the peer can serve.
- **`/szn/audio/1`**: `Range {pcm_id, first_frame, frame_count}` → `{flac: bytes, proof: bytes}`.
  `flac` is a complete FLAC stream holding exactly those frames; `proof` is a bao-tree range proof for the byte range
  `[16 + first_frame × frame_size, 16 + (first_frame + frame_count) × frame_size)` of S (block size 16 KiB).
  Maximum 1 MiB of PCM per request.
- **`/szn/blob/1`**: `Range {hash, start, end}` → `{data, proof}`, same bao scheme over the blob bytes.
- A peer that sends data failing verification is dropped for the rest of the download.

## 9. Local files

- Config: `$XDG_CONFIG_HOME/sazanami/config.toml`; data: `$XDG_DATA_HOME/sazanami/` (SQLite, identity, blobs,
  outboard cache). Every command takes `--data-dir` for tests and multiple local nodes.
- Identity key file mode 0600. The backup key is written once to a separate file the user is told to move offline.
- Downloads: `<download dir>/<artist> - <title> [<catalog>]/` with the original file names when the record has them,
  the original log, cue and scans, FLAC tags from the record (TITLE, ARTIST, ALBUM, ALBUMARTIST, TRACKNUMBER,
  DISCNUMBER, DATE, CATALOGNUMBER, LABEL, MusicBrainz IDs). Image layout rebuilds the image file and cue.
