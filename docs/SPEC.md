# Sazanami spec v1

Exact formats that every implementation must agree on. Why each choice was made: [DESIGN.md](DESIGN.md).
Anything marked **(verify)** must be checked against real logs or reference implementations before it is frozen;
record the result here. Byte-level examples for every format are in the golden vectors (Appendix A).

## 1. Text encodings

- Hashes (`pcm_id`, `version_id`, `toc_id`, `entry_id`, blob hashes): 32 bytes, lowercase hex in text. The CLI accepts
  any unique prefix of 8+ hex characters.
- Keys: **bech32m** (BIP-350) of the 32-byte ed25519 public key, lowercase. Identity (root) keys use the HRP `szn`,
  device keys `szd`. A key is 62 characters: `szn1`, 52 data characters, 6 checksum characters. Decoders reject mixed
  case, a wrong checksum (a bech32 checksum included), a wrong HRP, a wrong length or nonzero padding bits. A key in
  all upper case is accepted, as BIP-350 allows (QR codes); keys are always printed in lower case.
- Fingerprint shown to users: the first 16 data characters after `szn1` (80 bits), or after `szd1` for a device key.
  The profile page shows the full key.
- Follow link: `sazanami://follow/<key>`; the CLI also accepts a bare key.
- Invite link of a private group: `sazanami://join/<data>` (§13).

## 2. Canonical PCM and `pcm_id`

The canonical stream `S` of a track is a 16-byte header followed by the samples:

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | ASCII `SZP1` |
| 4 | 4 | sample rate, u32 LE |
| 8 | 2 | bits per sample, u16 LE: 16 or 24 |
| 10 | 2 | channels, u16 LE: 1 or 2 |
| 12 | 4 | reserved, 0 |

Samples: interleaved frames (stereo: left, right). Each sample is the signed integer value of the source sample,
LSB-aligned (never shifted to the top of a container), sign-extended to `bits/8` bytes, two's complement,
little-endian.

`S` without its header is exactly the data FLAC hashes for its STREAMINFO MD5 (verified on 105 16-bit and 46 24-bit
sample tracks).

`pcm_id = BLAKE3(S)`.

**Bits** = the valid bits per sample the source declares:

| Source | Bits from | Sample values |
|---|---|---|
| FLAC | STREAMINFO bits per sample | as decoded. symphonia returns them shifted left by `32 − bits`: shift right arithmetically |
| WAV | `wValidBitsPerSample` if the format is `WAVE_FORMAT_EXTENSIBLE`, else `wBitsPerSample` | container value shifted right arithmetically by (container bits − valid bits). A nonzero bit below the valid bits rejects the file |
| AIFF | `sampleSize` | as for WAV, big-endian container |
| ALAC | bit depth in the magic cookie | as decoded. symphonia returns them shifted left by `32 − bits`: shift right arithmetically |
| TAK, APE, WavPack, TTA (ffmpeg) | the container header; ffprobe's `bits_per_raw_sample` must agree when it is not 0 (its 16-bit decoders report 0) | ffmpeg's output as `pcm_s32le`, shifted right arithmetically by `32 − bits` (the same values as `s16` as is and `s32` shifted) |

v1 accepts only bits 16 or 24 and 1 or 2 channels. Everything else is rejected at import: 8-bit, 20-bit and other
depths, 32-bit, float PCM, more than 2 channels, a sample rate of 0. Nothing is measured: a 24-bit file whose low byte
is always zero stays 24-bit.

**Frame size** `fs` = channels × bits/8 bytes. A CD track (44100 Hz, 16-bit, stereo) has 4-byte frames; 588 frames
make one CD sector. A track's `frames` = (length of `S` − 16) / `fs`.

## 3. CD values

- **TOC**: the list of all tracks on the disc, in order, each `{n, lba, audio: bool}`, plus the lead-out LBA. An LBA
  is the track's index 01 position; LBAs exclude the 150-sector lead-in (track 1 usually starts at 0). Data tracks are
  listed (enhanced and mixed-mode CDs).
- `toc_id = BLAKE3("SZT1" || u8 track_count || for each track: u8 n, u32 LE lba, u8 audio || u32 LE leadout)`.
- Derived IDs (for lookups only): MusicBrainz DiscID, AccurateRip disc IDs (id1, id2, CDDB ID), CTDB TOC string.
  AccurateRip's id1 is the sum of the audio tracks' LBAs plus the lead-out; id2 the sum of `max(lba, 1) × k` over the
  audio tracks (k = 1, 2, …) plus `max(leadout, 1) × (audio tracks + 1)`; the CDDB ID is CUETools'
  `CalculateCDDBId`, over every track, data tracks included. The lead-out is the disc's (after a final data track).
  Verified: equal to the DiscID XLD prints in 6/6 OPS fixture logs (one with track 1 at LBA 35), and the dBAR files
  of 3 sample discs on accuraterip.com carry the same id1, id2 and CDDB ID (all-audio discs). MusicBrainz DiscID
  and CTDB TOC string, and all IDs on discs with data tracks first or last, **(verify)**.
- **First and last audio track**: the lowest- and highest-numbered audio tracks of the TOC. On a mixed-mode CD (track
  1 is data) the first audio track is track 2.
- **Track boundaries**: track n spans from its index 01 to the index 01 of the next TOC entry (gaps appended to the
  previous track). The last audio track ends at the lead-out, or, when a data track follows, at that track's LBA
  minus 11400 (verified: EAC's TOC table ends it exactly 11400 sectors before the data track in both enhanced-CD
  logs of the OPS fixtures, and CUETools' log parser uses the same gap, 152 × 75). A log's TOC table does not mark
  data tracks: a last track that starts exactly 11400 sectors after the previous track's end is a data track; others
  are known only from a cue sheet (`TRACK nn MODE1/2352` and the like).
- **Track 0 (HTOA)**: the audio between LBA 0 and track 1's index 01, when track 1 is an audio track and its index 01
  is above 0. Track 0 is not in the TOC. In a track rip it is a file of its own (§12), in an image rip the image's
  first slice.
- **crc32**: CRC-32 (IEEE 802.3, as zlib `crc32`) over the track's sample bytes (`S` without its header). Equals EAC
  "Copy CRC" when the log says "Null samples used in CRC calculations: Yes" (verified: 77/77 sample tracks), and XLD
  "CRC32 hash".
- **crc32_skip_zero**: the same CRC over the sample bytes with every 16-bit sample (one channel, 2 bytes) whose value
  is 0 left out. Whole frames are not the unit (the two differ on every sample track). Equals EAC "Copy CRC" when the
  log says "Null samples used in CRC calculations: No" (CUETools' EAC-compatible code does this), and XLD "CRC32 hash
  (skip zero)" **(verify)** with an XLD log.
- **ar1, ar2**: AccurateRip v1 and v2 CRCs. Let the track have n frames, let `w_i` be frame i (1-based) read as a u32
  LE (left sample in the low 16 bits), and let `lo` = 2940 on the first audio track, else 1, and `hi` = n − 2940 on
  the last audio track, else n. Then:
  - `ar1 = (Σ_{i=lo..hi} w_i·i) mod 2^32`
  - `ar2 = (Σ_{i=lo..hi} ((w_i·i) mod 2^32 + floor(w_i·i / 2^32))) mod 2^32`

  Verified: ar2 matches 34/34 log values on 3 sample albums; on 2 of them track 1 matches only with `lo` = 2940. ar1
  follows CUETools' code; no sample log carries a v1 value. Mixed-mode and enhanced CDs **(verify)**.
- crc32, crc32_skip_zero, ar1 and ar2 exist only for tracks of `cd` releases at 44100/16/2. ar1 and ar2 are never
  given for track 0.
- **Image rips**: the image is the concatenation of the disc's tracks' sample bytes (`S` without header) in order,
  track 0 first when present. The log's range CRC is over the whole image. At import the cue gives the slices; after
  import, the record's `frames` define them and the cue is never used for slicing.

## 4. Version, blob and piece IDs

- `version_id = BLAKE3("SZV1" || u32 LE track_count || pcm_id…)`, over the tracks of all discs in record order, which
  is (disc n, track n) order. Track 0 is left out (it stays in the record and is rebuilt).
- Blob hash = BLAKE3 of the blob's bytes. Blobs (logs, cues, playlists, pictures, scans, tags snapshots, thumbnails,
  keep lists) are hashed and sent exactly as found or made. Nodes may store them compressed (zstd) on disk.
- **Pieces**: piece k of a track is bytes `[b0, b1)` of `S`, where `b0 = k·2^20` and `b1 = min(L, b0 + 2^20)`, with
  `L = 16 + frames·fs`. Piece 0 includes the header. The frames that cover piece k are `[f0, f1)`:
  - `f0 = (max(b0, 16) − 16) div fs`
  - `f1 = ceil((b1 − 16) / fs)`

  Blobs over 1 MiB use the same 1 MiB grid over their bytes (no header, no frames).
- **Outboard**: the bao-tree 0.17 post-order outboard (`PostOrderMemOutboard`, `BlockSize::from_chunk_log(4)`, so 16
  KiB blocks) of `S` or of a blob. Its root equals the BLAKE3 hash. It holds, for every tree node above block level in
  post-order, the 64-byte pair (left child hash ‖ right child hash), with no length prefix. Its length is
  `64 × (ceil(size / 16384) − 1)` bytes, and 0 for data of 16 KiB or less (verified: 209,856 bytes for 53,736,176
  bytes of data). Data of 16 KiB or less is checked against its hash directly.

## 5. Keys, entries, feeds

### Keys

- **Root key**: the identity. Signs only `device` and `revoke` entries. The key file is mode 0600 and may be encrypted
  with a passphrase (age v1, scrypt recipient).
- **Device key**: one per computer and identity; signs every other entry. A node holding several identities has one
  device key for each (§10).

### Recovery phrase

A root key can be written down as 24 words and restored from them. Device keys have no phrase.

- Encoding: the root key's 32-byte ed25519 seed (the RFC 8032 secret key) is the BIP-39 entropy, used as it is. The
  256 bits of the seed, then an 8-bit checksum, the first byte of SHA-256 of the seed, make 264 bits; read most
  significant bit first, they are 24 indices of 11 bits into the BIP-39 English word list (2048 words, SHA-256
  `2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda`; the copy in
  `crates/szn-model/src/bip39_english.txt`). This is BIP-39's mnemonic for 256 bits of entropy; there is no PBKDF2
  seed step, no extra passphrase and no BIP-32 derivation. The phrase is printed as the 24 words in lower case,
  joined by single spaces.
- Parsing: the text is split on runs of Unicode White_Space (leading and trailing whitespace ignored), and each token
  is lowered in ASCII. Only whole words of the list are accepted: no 4-letter prefixes, no numbering. Checks, in this
  order: 24 words (else the number found); each word in the list (else the first that is not, with its position
  from 1); the checksum.
- The phrase encodes the seed, not the key file: it restores the root key exactly (the same seed, hence the same
  `szn1…` key), whether its file was encrypted or not. The passphrase of an age-encrypted root key file is not part of
  the phrase.

### Encoding

Entries are **deterministic CBOR** (RFC 8949 §4.2.1):
- definite lengths only; shortest-form integers and lengths;
- map keys are text strings, at every depth, sorted by the bytewise order of their encodings (for text keys this is
  shorter first, then bytewise);
- no duplicate keys; no tags, floats, `null`, `undefined` or other simple values; booleans allowed; text is valid
  UTF-8;
- an optional field is omitted, never `null`;
- nesting depth at most 16, counting maps and arrays: the entry map is depth 1, a map or array in it depth 2;
- nothing after the top-level item.

A receiver decodes `entry_bytes` to a generic value, re-encodes it under these rules, and rejects the entry unless the
bytes are identical. Unknown keys are kept and ignored (forward compatibility). Maximum entry size: 256 KiB.

The tags snapshot and keep-list blobs use the same rules.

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

- An entry of a private group also has `"group": bstr(32)`, the group's ID (§13).
- Signature: ed25519 (RFC 8032, strict verification: ed25519-dalek `verify_strict`) by `signer` over
  `"SZE1" || entry_bytes`.
- On the wire and on disk: CBOR array `[entry_bytes: bstr, sig: bstr(64)]`.
- `entry_id = BLAKE3(entry_bytes)`.
- Entries are standalone: no sequence numbers, no chain.

### Validity

An entry is valid when all of these hold:
1. The signature verifies, the encoding passes the check above, and the entry is at most 256 KiB.
2. `v` is 1. Entries with another `v` are stored and relayed, not interpreted.
3. `device` and `revoke`: signer == author. Every other type: signer != author, and the signer is a valid device of
   the author (rule 6).
4. `device.key` and `revoke.key` differ from the author.
5. Revocation is permanent and ignores timestamps: a later `device` entry does not re-authorise a revoked key. Several
   `device` entries for one key are allowed; the label of the latest is shown.
6. An entry signed by device key D is valid only if a valid `device {key: D}` by the author exists and, when one or
   more valid `revoke {key: D}` exist, the entry's ID is in the union of their keep lists.
7. A `retract` names an entry of the same author whose type is not `device`, `revoke` or `retract`; otherwise it is
   invalid. Retracts are permanent.
8. The entry is not "from the future" (see Clocks).

A `device` or `revoke` entry signed by a key other than its author's (rule 3) is refused with the signature check of
rule 1: only the author's own signature counts for them. It is neither stored nor recorded as invalid, and the peer
that sent it is dropped for the session, so no other key can add to an author's key entries.

Entries with an unknown `type` are valid when rules 1–3 and 8 hold; they are stored and relayed, not interpreted. An
unknown value in a known enum: a file `role` reads as `other`, a release `kind` reads as `other`, and a `note` with an
unknown `kind` or `target` variant is ignored.

When a `revoke` or a keep-list blob arrives, every derived view is recomputed: trust sets, notes, supersede and
retract state, groups, ranking, announces.

Every response that carries an entry signed by a device key also carries every `device` and `revoke` entry of that
author and their keep-list blobs (once per response).

### Clocks

- A receiver treats an entry with `ts` more than 10 minutes ahead of its own clock as not yet valid: stored, not
  interpreted, not relayed, until its clock reaches `ts − 10 min`.
- A signing client sets `ts = max(now_ms, 1 + the highest ts among the identity's entries in the same register)`.
  Registers: (author, `trust`/`untrust`, key), (author, `block`/`unblock`, key), (author, `profile`).
- The **active** entry of a register is the valid, non-retracted entry with the highest `(ts, entry_id)`, entry_id
  compared bytewise. If there is none, nothing is active.

### Entry types

**`device`** (signed by the root) `{ "key": bstr(32), "label"?: tstr }`
The label is omitted by default (the UI shows the device fingerprint); the user may set one.

**`revoke`** (signed by the root) `{ "key": bstr(32), "keep"?: [bstr(32)], "keep_blob"?: blob_hash }`
Entries signed by the revoked device key are invalid, except those whose IDs are listed in `keep` or in the
`keep_blob` (a CBOR array of entry IDs, used when the list does not fit in the entry). A node may delete invalid
entries but keeps their IDs, so it does not fetch them again. The keep-list blob travels with the revoke. While it is
missing, the device's entries are hidden and not relayed, but stay stored and are re-checked when it arrives.

**`profile`** (active entry wins) `{ "name": tstr, "about"?: tstr, "avatar"?: blob_hash }`
The avatar is a JPEG or PNG of at most 256 KiB and travels with the profile.

**`release`**
```
{
  "kind": "cd" / "digital" / "vinyl" / "cassette" / "other",
  "folder": tstr,                              ; original release folder (or ZIP name without .zip), one component
  "container"?: { "zip": tstr, "root"?: tstr },  ; the ZIP's file name, and its single top folder if it has one
  "title": tstr, "artist": tstr,               ; artist = circle for doujin
  "title_latin"?: tstr, "artist_latin"?: tstr, ; romanised or Latin forms for search
  "catalog"?: tstr, "event"?: tstr, "label"?: tstr,
  "date"?: tstr,                               ; ISO 8601: YYYY, YYYY-MM or YYYY-MM-DD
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
  "files": [ { "path"?: tstr,                            ; relative, "/" separators; omitted for tags and thumb
               "role": "log" / "cue" / "playlist" / "cover" / "scan" / "booklet" / "tags" / "thumb" / "other",
               "disc"?: uint, "blob": bstr(32), "size": uint } ],
  "supersedes"?: bstr(32)                      ; entry_id of an older release by the same author
}
```
- `as_downloaded` is true only when the importer says the files are exactly as the store sent them.
- Relative paths are below `container.root` when the release came from a ZIP with a top folder, else below the ZIP
  root or the release folder.
- For image rips, `path` on each track names the image file; the tracks' `frames` give the slices (§3).
- The `tags` file (one per release, no path) is a CBOR blob:
  ```
  { "v": 1,
    "files": [ { "path"?: tstr, "disc"?: uint, "n"?: uint,   ; the audio file: by path, or by disc and track
                 "vendor": bstr,                             ; raw vendor string (empty for non-FLAC sources)
                 "comments": [bstr],                         ; raw "KEY=value" bytes, in their original order
                 "pictures": [ { "type": uint, "mime": tstr, "desc": bstr, "width": uint, "height": uint,
                                 "depth": uint, "colors": uint, "blob": bstr(32) } ],
                 "cuesheet"?: bstr } ] }                     ; raw FLAC CUESHEET block, if any
  ```
  One element per audio file of the release (one for an image file), in the order the tracks list them. Comments are
  copied as raw bytes, even when they are not UTF-8 or have no `=`. PICTURE fields are copied verbatim, never
  recomputed (the CD samples have 0×0). FLAC comments named `METADATA_BLOCK_PICTURE` or `COVERART` stay in
  `comments`. Non-FLAC tags map to Vorbis comment names (§12).
  A node reads a snapshot of at most 16 MiB (`size` in the record; a larger one is not fetched or read: downloads
  get tags from the record and say so) and at most 262,144 CBOR items, counting every map, array, string and integer
  (one with more is malformed). The importer warns about a snapshot over either limit.
- The `thumb` file (no path) is a JPEG of at most 256 px on its longest side, made from the cover the same way on
  every system, so that the same cover gives the same bytes: the cover is decoded (a JPEG without processor-specific
  code), shrunk with a Lanczos3 filter when a side is over 256 px (the image crate's resampling, with a portable
  sine), put on white where it is transparent, and encoded at quality 85.

A release is invalid unless:
- `discs[].n` are strictly increasing, starting at 1; at most 99 discs;
- `tracks[].n` are strictly increasing within a disc; at most 999 tracks per disc; track 0 only on discs with `cd`;
- `cd` is present on every disc of a `cd` release and on no other; `digital` is present iff `kind` is `digital`;
- on a disc with `cd`, every track n ≥ 1 is an audio track of its TOC;
- `rate` > 0, `bits` is 16 or 24, `channels` is 1 or 2, `frames` > 0;
- every `path`, `folder`, `container.zip` and `container.root` follows the path rules (§10); `path` is present on
  every file except `tags` and `thumb`; among all track and file paths of the record, no path equals another or is
  a folder of another after NFC and full case folding (`a` with `a/b`), except that tracks of one image disc share
  their image's path;
- there are at most 10,000 files.

`supersedes` is honoured only when the target is a `release` by the same author; otherwise it is ignored and the
record stays valid. A release is hidden while at least one valid, non-retracted release supersedes it. When several
releases supersede one record and are themselves not superseded, all of them are shown.

**`trust`** `{ "key": bstr(32), "note"?: tstr }`
**`untrust`** `{ "key": bstr(32) }`
**`block`** `{ "key": bstr(32), "reason"?: tstr }`
**`unblock`** `{ "key": bstr(32) }`

**`note`**
```
{ "target": { "entry": bstr(32) } / { "version": bstr(32) } / { "track": bstr(32) } / { "toc": bstr(32) },
  "kind": "preferred" / "bad_rip" / "metadata" / "same_release" / "comment",
  "text"?: tstr,
  "fields"?: { tstr => tstr },     ; for "metadata"
  "other"?: target }               ; for "same_release"
```
- A target map has exactly one key.
- `metadata` fields use upper-case Vorbis comment names. With an `entry` or `version` target only album fields count:
  `ALBUM`, `ALBUMARTIST`, `DATE`, `CATALOGNUMBER`, `LABEL`, `EVENT`. With a `track` target only track fields count:
  `TITLE`, `ARTIST`, `COMPOSER`, `LYRICIST`, `ARRANGER`, `GENRE`, `COMMENT`, and any other name that is not an album
  field. An empty value deletes the key.
- The release fields `title`, `artist` and `catalog` are shown as corrected by `ALBUM`, `ALBUMARTIST` and
  `CATALOGNUMBER`.

**`retract`** `{ "entry": bstr(32) }` (validity rule 7)

**`group`**, **`member`**, **`unmember`**, **`peer`**: the entries of private groups (§13).

## 6. Trust computation (local)

- `followed` = every identity the node holds (§10), then the keys the user follows, in priority order: the main
  identity, the node's other identities in the order added, then the followed keys in the user's order (a local
  setting, not published). An identity of the node counts whether the node can sign as it or not (a joined identity
  whose device key is not added yet, or was revoked).
- `blocked` = the user's own blocks ∪ keys with an active `block` from a followed key, minus `followed`.
- `trusted` = (`followed` ∪ keys with an active `trust` from a followed key) − `blocked`. A key both trusted and
  blocked by followed keys is blocked.
- One level only: trusts made by trusted-but-not-followed keys are not applied.
- Notes (`preferred`, `bad_rip`, `metadata`) count only from followed keys. Conflicting notes: the higher key in the
  priority order wins. Notes from other keys are shown, never applied.
- The keys the user follows are the main identity's follow list (§10). The node's other identities have none: no
  follows are stored or published for them. Like the main identity, each of them counts as followed: its `trust`
  and `block` entries apply (one level), its notes count, and its records are trusted.
- Replicated feeds = `followed` ∪ `trusted` (the node's identities included), with per-author quotas. Quotas count the
  entries held (in the reconciliation set (§9), pending, or signed by a revoked device), the small blobs they
  reference, and the entries on the busiest UTC day by `ts` among those held. The node's identities are never pruned
  from the unknown-author cache.

| Author | Entries | Small blobs | Entries per UTC day |
|---|---|---|---|
| the user (every identity the node holds) | no limit | no limit | no limit |
| followed | 200,000 | 1 GB | 20,000 |
| trusted, not followed | 20,000 | 100 MB | 2,000 |
| the trusted keys charged to one followed key, together (on top of their own) | that key's limit (200,000 by default) | that key's limit (1 GB by default) | no limit |
| with a limit `S` set by the user | ⌈S / 5,000⌉ | `S` | ⌈S / 50,000⌉ |

- **Trusted keys share.** A key trusted and not followed is charged to the first followed key in the priority order
  whose `trust` names it. The keys charged to one followed key share a budget: together they hold at most that
  key's entry and small-blob limits in force (its own limit if the user set one, else 200,000 entries and 1 GB), on
  top of each key's own quota. So the keys a followed key trusts cost no more together than the followed key
  itself, however many there are. A key that one of the node's identities trusts first, or whose limit the user
  set, keeps its own quota only. Raising the followed key's limit raises the budget. A key's level is the higher of
  its quota's and its budget's; over either, it is synced as over its quota (only control entries, below; only
  `device` and `revoke` at twice the budget). The warning shows the budget's measure when the budget is the reason
  for it (higher than the key's own level, or both `near` and the budget closer).
- **Limits set by the user.** The user can set a limit for a followed or trusted author, as a size `S` of small
  blobs (1 byte to 2^63 − 1; sizes are decimal, 1 GB = 10^9 bytes). The entry and per-day limits scale with it as in
  the defaults, which the formulas give back for 1 GB and 100 MB. The node keeps it with the author (`store.sqlite`,
  §10) while the author is followed or trusted, whichever its class; doubling sets twice the limit in force, and
  `default` removes it. The node's identities have no limit. A new limit applies from the next sync round.
- **Warnings.** At 80 % of the entry or small-blob limit the author is `near` its quota; at or over any of the three
  limits it is `over`. The node shows both, with the measure closest to its limit, what is used and the limit
  (`812 MB of 1 GB`); the per-day limit is shown only when it is the one reached. As the busiest day counts every day
  held, a per-day limit once reached stays reached until the limit is raised.
- **Over a quota**, the node keeps what it holds and takes only the author's control entries: `device`, `revoke`,
  `retract`, `trust`, `untrust`, `block`, `unblock` and `profile`. They say who signs for the author and what it
  takes back, trusts, blocks and is called: a stolen device key is still revoked, and a retract, trust or block
  still applies, on every node that replicates the author. `profile` is one of them because it names the author
  everywhere the node shows it, the warning included, and a thief's renaming must be undone like the rest; it is a
  register (only the active one counts) with one avatar blob of at most 1 MiB.
- **Bounded cost.** Control entries are taken while the author holds fewer than twice its entry limit and twice its
  small-blob limit; past that, only `device` and `revoke`. A node takes at most 1,000 `device` and `revoke`
  entries of an author with a quota (held or recorded as invalid; only the author can sign them, §5). A `revoke` of a
  device key the author has authorised and not revoked yet is always taken, whatever the quota and that cap: it is
  what stops a stolen device. Root-signed entries otherwise go in whatever the quota (other entries depend on them).
- **Pending entries.** Anyone can sign an entry in an author's name with a key the author never authorised, or one
  the author revoked, or that breaks a validity rule (§5). Of each replicated author, the node's identities included,
  a node takes at most 1,000 entries whose signer it does not know or that wait for a keep list or are invalid by
  revocation, and recorded invalid entries, together; and at most 4 MiB of the bytes of those it keeps. Honest peers
  never send such entries (an answer carries the `device` and `revoke` entries its entries need). Entries whose
  signer is unknown and recorded invalid IDs are forgotten 7 days after they came, whatever the author, unless the
  user kept them; a later answer may bring them back. Seven days give a `device` entry that comes late (another peer,
  a later round) time to come, while bounding how long forged entries hold the budget. The others stay: only the
  author's own `revoke` makes them.
- **Sync.** Authors over a quota sync in typed sessions (§9) for the control types, or for `device` and `revoke`
  past twice the quota, so the IDs of their other entries are neither learned nor fetched; once under the quota
  again (a raised limit), their full sync resumes. Within a round the node counts what it stores per author: the
  entries, the entries of each day on top of those it held that day, and the bytes of the small blobs it did not hold
  that come with them. Entries past the room left are not stored or recorded (they read as already known), so they
  are fetched once they fit; an entry that comes while some small-blob room is left goes in with its blobs, even past
  the limit.
- **Leaving the replicated feeds.** When the node stops replicating an author, for whatever reason (the user
  unfollows, untrusts or blocks them, a followed key's `untrust` or `block` arrives, the followed key whose `trust`
  carried them is unfollowed), it drops the author's feed at once: every entry of theirs it holds or has recorded,
  whatever its status. An author still replicated another way (followed, or trusted by the user or another followed
  key) keeps everything; the node's identities are always replicated, and so, for this rule and the unknown-author
  cache, are the members of every private group the node is in or was in (§13), whose entries come through the
  group's node and are stored in their feeds. A removed member is replicated only as anyone is (followed or
  trusted): when it is not, its public feed goes like anyone's, while its group entries stay (§13, validity 6) with
  its `device` and `revoke` entries, which move to the unknown-author cache and stay there while its group entries
  do. The node keeps what the user acted on: the
  author's records the user downloads (from the moment the download starts) or holds a track of (in a library folder
  or the download store), with what they need to stay valid and shown: the author's `device` and `revoke` entries,
  active `profile` and `retract`s of those records. They stay from then on, whatever the trust sets (the user acted on
  them, §9). The rest goes: other records, notes, `trust`s and `block`s, pending and invalid entries. Entries stored
  while their author was not replicated (from `Find`, §9) are the unknown-author cache, with its own rules; when
  their author becomes replicated they join the feed. Following the author again brings the feed back at the next
  sync round; until then a sync takes no entry of theirs (a round running when the author left stores none past its
  end, when the feeds are checked again). The node checks after every follow, unfollow, change of priority order,
  `trust`, `untrust`, `block`, `unblock` and retract of a `trust` or `block` of the user's, after each sync round,
  every 10 minutes and at start: a feed left while the daemon was stopped, or before this rule, goes then. (A node
  holding entries from before this rule counts them all as feed entries, so those it had from `Find` of authors
  not replicated go once too, but for the records of tracks it holds.) Stored blobs that nothing references any more
  go with the daily sweep (§9); library files, and so downloaded ones, are never deleted.

## 7. Album groups and ranking (local)

### Groups

A shared `pcm_id` never groups albums. Group edges join records that are both valid and authored by the user or a
trusted key:
1. same `version_id`;
2. same `toc_id`;
3. same `ids.mb_release`, or same `ids.vgmdb`;
4. a `same_release` note from a trusted key joining its `target` and `other`.

Groups are the connected components of these edges. A record by an unknown author joins the group of the first
trusted record it matches by rule 1, 2, then 3, or forms its own group, and never joins two groups. The release page
shows the reason for each edge.

### Ranking versions within a group

Before the user holds a version's audio, only records by the user or by trusted authors give it "verified", a bound
log or a log score; claimed values from unknown authors are shown, never used. Once the user holds the audio, binding
and AccurateRip are recomputed from the real PCM.

A note's target applies to:
- `version`: that version;
- `entry`: that release's version;
- `track`: every version holding that `pcm_id` (ranking only);
- `toc`: nothing in ranking.

For each followed key, only its latest (highest `(ts, entry_id)`) non-retracted `preferred` or `bad_rip` note on a
version counts. When followed keys disagree on a version, the higher key in the priority order wins.

Order, with the reasons shown:
1. A followed key's `bad_rip` sends the version to the bottom, flagged.
2. A followed key's `preferred` sends it to the top.
3. Verified accurate: AccurateRip match on every track, or a bound log scoring 100.
4. Number of distinct trusted **authors** (not signers) with a record of this version.
5. Best log score.

**Log checks.** The node checks in the background the logs of the records of the user and of followed and trusted
authors (the facts for 3 and 5, kept in the store), and those of any record for `szn whois` and `szn log`. Records
come from peers, so these checks have fixed limits, far above what a real release needs:
- each log blob is read and scored once, however many files, tracks or records name it;
- a log whose held blob is larger than a small blob (1 MiB, §9) is not read, whatever size the record states;
- at most 1,000 `log` files of a record, and at most 32 MiB of its distinct logs in all (in the order of its files,
  whichever disc is asked for), are checked;
- one run of checks (one record's logs in the background, one `whois` or `log` request) reads at most 32 MiB of logs
  and starts no log after 20 s;
- a log the checker fails on (it stops with an error, or takes more than 10 s) is not checked again while the daemon
  runs;
- the background check writes the record it is on to `facts.pending` in the data folder until the record's facts are
  stored; a record the daemon stopped on twice (killed or crashed) gets empty facts instead of a third try.

A log left out says why (`problem` in the API's answers: "not checked: …"). A record with a log left out has no log
score; its facts are stored all the same, so the background check does not take it again.

An AccurateRip result the node could not get (the lookup failed, or the `accuraterip` setting was off) counts
as no match, and is asked again later; no lookup is made for 10 minutes after one failed.

## 8. DHT and bootstrap

libp2p Kademlia, protocol `/szn/kad/1`, with Sazanami's own SQLite-backed record store. A different DHT
implementation later uses a new protocol name (`/szn/kad/2`). Kademlia streams time out after 30 s, like the
request protocols other than audio (§9).

Only the public node takes part. The nodes of private groups (§13) neither announce nor look up, and no node
announces a group record's version, TOC or feed.

Provider record keys are `BLAKE3(namespace || id)`, the namespace as ASCII bytes with no terminator:

| Namespace | id | Announced by |
|---|---|---|
| `szn/v1/version` | version_id | nodes holding at least one verified piece of a track of that version (library or download store), for versions of records by one of the node's identities or a trusted author |
| `szn/v1/toc` | toc_id | authors of records with that TOC, for their own records (every identity the node holds) |
| `szn/v1/feed` | author key | nodes holding that author's feed (the author included) |
| `szn/v1/mirror` | none (the key is `BLAKE3("szn/v1/mirror")`) | nodes in mirror mode |

**Record store**:
- The limits below count addresses this way: an IPv4 address exactly, an IPv6 address by its /64; a provider
  connected only through a relay counts as the relay's address (the IP of this node's own connection to the relay,
  else the IP in the circuit address, else the relay's peer ID). A record whose provider is not connected is refused.
- No fixed cap on the number of keys; a disk budget (setting, default 1 GB) evicts the records stored last, so that a
  flood of new records cannot push out the older ones (a refresh keeps a record's place).
- At most 20 providers per key, and at most 2 of them per address (this machine excepted: local test networks). When
  a key is full, a new provider replaces the one with the oldest refresh if that refresh is older than 24 hours; else
  it is refused and the older providers are kept.
- At most 2,000 keys stored per remote peer ID and 10,000 per address.
- A refresh from another address moves the record to that address only within that address's limits.

**Announcing**:
- Republish every 22 hours; provider records live 48 hours.
- Spread republishes evenly over the period.
- A provide whose lookup reached no peer (all timed out or could not be reached) did not happen: the key is provided
  again at the next announce run, within the budget.
- A key counts as provided across restarts only once its provide was made 10 seconds before (libp2p reports a provide
  made when it hands the record to the connections, before it is sent): one still queued, running or just made when
  the node stops is provided again after it starts.
- Announce budget: at most `announce_per_hour` provides per hour (setting, default 300). As each key is provided again
  every 22 hours, the budget keeps `22 × announce_per_hour` keys. Keys beyond the budget are dropped in this order of
  priority (kept first): the mirror key, the node's own feed, `toc` keys, `version` keys (most recently used first),
  feeds of followed keys, other feeds.

**Lookups**:
- Use disjoint query paths and do not stop at the first 20 providers.
- A sync round's lookup of a feed's providers (§9) takes the providers found until 2 s after the first one came, or
  none if none came within 3 s, without waiting for the rest of the query. The query goes on, up to 10 s, and the
  providers it finds after that are kept for an hour and come after the found ones in the next lookup of the feed. A
  query waits for every peer it asks, and a peer that is gone holds it for the 7 s dial timeout. Between 16 nodes
  the first provider came within 50 ms; on the internet a step of the query that dials a new peer (about 4 round
  trips, then its answer) takes about 1.5 s at 300 ms a round trip, and 3 s leaves two.
- Peers learned from `Have` responses (§9) are used alongside the DHT.
- **Orphan lookups**: local database, then connected peers (`Find`, 8 at a time, directly connected ones first;
  once every track is found, no more peers are asked and the peers already asked get up to 1 s to answer), then up
  to 5 providers of `szn/v1/mirror` (`Find`), then providers of `szn/v1/toc` when a TOC is known. Each step after the
  connected peers runs only while a track is still unknown.
- Single orphan tracks are not announced.

**Bootstrap**: the peer cache from earlier runs and the built-in address list, dialled in parallel. The built-in list
holds each public node's IPv4 and IPv6 addresses, and every address is dialled: a node with IPv6 then has a peer that
sees its IPv6 address, which hole punching and AutoNAT start from. Publicly
reachable nodes:
- listen on IPv4 and IPv6, TCP and QUIC;
- run a libp2p relay server with the default limits (2 minutes, 128 KiB per circuit).

**Reachability**:
- A node has the addresses peers see it at (identify) tested by AutoNAT v2; an address a peer dialled back is
  confirmed. UPnP mappings and the `p2p_external` setting confirm addresses too and are tested the same way: a mapped
  address peers cannot reach (a firewall on the machine drops what the router forwards) is withdrawn; a configured one
  stays, with the failed test in the status.
- Public addresses are tested only through peers connected over a public address that is not a public IP of the node
  itself (one of a confirmed address: a candidate is only what a peer says it sees); private and loopback ones only
  through peers on a private network or this machine; none through relays. A peer behind the same router reaches the
  router's public address through hairpin NAT whatever the internet can. A network change (§10, `/api/network`)
  forgets every verdict: addresses are tested again, through the peers connected from then on.
- A dial (connection, encryption, multiplexing) times out after 7 s, under the 10 s an AutoNAT server gives a request,
  so that an address behind a firewall that drops packets is found unreachable rather than left untested.
- A node is *public* when a public IP address or a DNS name of it is confirmed, *private* when AutoNAT found a public
  address of it unreachable and none is confirmed, else *unknown*.
- Kademlia: a node is a DHT server when an address of it other than a relay circuit is confirmed (on the internet or a
  LAN), or with `assume_reachable`; else a client. Relay circuit addresses never count.
- With `assume_reachable`, the node's listen addresses are confirmed from the start, but not relay circuits, nor
  loopback addresses unless `p2p_listen` names a loopback address (a node for this machine only, as in tests): a
  listener on every interface gets the loopback addresses too, and a peer elsewhere that dials one reaches itself.
- Relay server: offered only by a public node with `relay_server` on (or with `assume_reachable`).
- A node with no public IPv4 address or DNS name confirmed listens through up to 2 connected peers that offer a
  relay, one reservation at a time; a relay whose reservation failed or closed is left alone for 2 minutes (not one the
  node closed itself: on a network change, with serving off, or once public on IPv4). It stops once one is confirmed. A
  node public on IPv6 only keeps its relays: nearly every peer has IPv4, not every one IPv6,
  and peers on IPv4 only reach it through them. Its circuit
  addresses go out with identify and in its provider records. A circuit address is made of a public address of the
  relay when one is known (the one dialled, else one the relay reported, IPv4 first), even when the connection to the
  relay is on the LAN: peers outside that network could not use a LAN one.
- QUIC: a node accepts connection migration (a peer whose address changes, by NAT rebinding or a phone moving between
  networks, keeps its connection; the connection still reports the address it opened from). Keep-alive 5 s and idle
  timeout 10 s; with the `phone` profile (`net_profile`, §10) keep-alive 25 s and idle timeout 60 s (the idle timeout
  in use is the lower of the two ends').
- The `phone` profile: a DHT client always, no AutoNAT server, ping every 2 min, identify every 30 min (and pushed when
  the listen addresses change), a Kademlia bootstrap every 30 min and after a network change, an AutoNAT probe a
  minute; desktop nodes: ping every 15 s, identify and Kademlia bootstrap every 5 min, a probe every 5 s. What it
  serves, relays and LAN discovery follow the network the app reports (§10, Network).
- DCUtR (`hole_punching`, on by default) turns a relayed connection into a direct one when the NATs allow it. A
  hole punch offers the addresses peers saw this node at and its confirmed ones (a node confirmed from the start, by
  `p2p_external` or `assume_reachable`, has no address that a peer reported). Once a
  direct connection to a peer opens, its relayed connections are closed (one that comes while a direct one is open
  stays: the peer could not use the direct one), and a request whose connection closed is sent again once over the
  other (not `/szn/feed/1` rounds, which have state: the whole sync starts again once).
- A relay carries introductions only: identify, DCUtR and Kademlia. The peer protocols (`/szn/feed/1`, recs, have,
  audio, blob) run on direct connections only: they are not offered on a relayed connection (a peer that asks over
  one is refused at protocol negotiation), and a request to a peer connected only through a relay waits up to 30 s
  for a hole punch (none with `hole_punching` off), then fails "blocked by NAT". The end that gets
  the hole-punched connection first closes the relayed one, which can reach the other end before its own
  hole-punched connection does: a relayed connection that closes while a punch runs leaves the requests waiting
  10 s more for a direct connection, then they fail as a closed connection. A feed sync that
  failed that way reports `relay_only: true` for the peer; an author whose feed providers all answered so in a
  round is shown as "Blocked by NAT" until a round reaches one of them directly. Its feed gets here
  when a node that can reach it holds it (a follower or a mirror, which announce it as a provider too).
- UPnP maps the listen ports of the address the machine reaches the internet from (its default route; not container
  bridges or VPNs), TCP and UDP. A stopping node removes its mappings.

**Addresses peers report** (identify, provider records): public addresses, DNS names and relay circuits are kept;
private ones (RFC 1918, `100.64.0.0/10`, `fc00::/7`) only from a peer connected over a private network or from this
machine; loopback ones only from this machine; link-local, unspecified, multicast, documentation and reserved ones
never. An address left out is never dialled (libp2p identify's own cache of reported addresses is off). Relay
circuits do not go into the Kademlia routing table. Provider records that come over a relayed connection
count against the relay's address (the record store limits above).

A dial of a peer that reaches another peer, or this node, shows that the peer is not at that address: a node restored
from a backup answers at its address with a new peer ID (§10, Backups), while provider records give its old ones there
for up to 48 hours. The address leaves the peer's addresses and the Kademlia routing table, and is not taken for it
again (from provider records, lookups or `Have` answers) for an hour, or until the peer connects. Until then the node
dials such a peer only at its other addresses, Kademlia's own queries too (they ask the providers other nodes list,
at the addresses of those nodes' records), and a provider lookup neither dials nor returns one that has none left.

The UI shows the path of each connection (direct, relayed, hole punched) and when a peer is reachable only through a
relay ("Blocked by NAT"). Both ends of a hole punch dial, and both dials may connect: a direct connection to a peer's public address
that opens while a relayed or hole-punched connection to it is open, or within 10 s of a hole punch with it or of the
close of a relayed connection to it, counts as hole punched.

## 9. Peer protocols

libp2p request-response, CBOR messages, one protocol per concern (and `/szn/group/1` on the nodes of private groups,
§13). Field names are fixed in `szn-net`. A message over its size, or with a list longer than its cap (Limits, below),
is undecodable: the receiver resets the stream. Semantics:

- **`/szn/feed/1`**: Negentropy set reconciliation.
  - Items are `(ts, entry_id)`.
  - The set is every entry the node holds by the listed authors that passed the signature and encoding checks,
    except entries that are invalid by revocation, waiting for a keep-list blob, or not yet valid by the clock rule.
    Retracted, superseded, unknown-type and other-`v` entries stay in the set.
  - A node fetches only entry IDs it neither holds nor has recorded as invalid. Entries failing the signature or
    encoding checks are never stored, and the peer that sent them is dropped for the session.
  - Each message carries `session: u64` and the authors (at most 1,000 per session). The responder keeps at most 8
    sessions per peer, each for 60 s after its last message. A message whose authors (or `types`) differ from its
    session's starts that session over, so an initiator can reuse its session IDs. The responder may answer from a
    copy of its set up to 10 s old, so an initiator starting a reconciliation takes the session ID it used least
    recently.
    `frame_size_limit` = 60,000.
  - The responder keeps at most 1,024 sessions of all peers together, and their sets take at most 256 MiB together
    (40 bytes an entry); a new session over the same authors and `types` as another shares its set when that set is
    under 10 s old and the responder's store has not changed since it was read. A new session past either limit is
    answered `busy` and not kept; the initiator tries again at its next round. Every minute the responder removes
    the sessions that have ended, and the sets no session uses.
  - A typed session: a message may also carry `types`, at most 16 entry `type` names of at most 64 bytes each
    (more is a bad request). The set is then only the authors' entries of those types. Nodes use it for authors over
    their quotas (§6). An initiator drops for the session a peer whose `Get` answer in a typed session holds an
    asked-for entry of another type. A responder that does not know the field ignores it and answers with the full
    set, so a typed session with it ends that way.
  - Then `Get {entry_ids}` (at most 1,000 IDs; more is a bad request) returns the entries, with the device and
    revoke entries they need (§5), and the small blobs they reference: `log`, `cue`, `playlist`, `tags`, `thumb`,
    keep lists and avatars, each at most 1 MiB. The responder builds the answer entry by entry in the order asked,
    each with what it needs that the answer does not carry yet, and stops before the response size or a list's cap;
    a first entry that does not fit with its blobs goes with those that fit. The initiator asks again for the
    rest.
  - An initiator's session stops reconciling after 10,000 rounds, or once it has learned 400,000 IDs to fetch, and
    fetches what it has learned. It stops after 10 minutes, and when a `Get` answer holds none of the entries asked
    for, with what it has stored. The next sync goes on from there; a node starts it at once when a session stopped
    at a limit, or failed, after storing entries. A failed session keeps what it stored. After a peer's session
    fails, the node skips its other full sessions of the round but still runs its typed ones, unless the peer was
    dropped or is reachable only through a relay.
  - A node syncs with each peer in a task of its own, one sync at a time with each peer, and stops a peer's syncs of
    a round after 30 minutes. A sync with a peer whose last dial failed less than 10 s ago, with no connection since,
    fails at once as a failed dial: a round's lookups dial the feeds' providers they find, and the round's sessions
    with one they could not reach, or a round queued behind another's sync with it, do not dial it again (each dial
    of a peer that is gone waits out the 7 s timeout, §8). A round reports within a minute; the peers still syncing
    then go on. A provider the round's lookups found that is not connected is waited for until it connects, up to
    2 s after it was found (it is dialled then): one not connected by then is reported as still syncing, and its dial
    and sync go on. `POST /api/sync`
    answers `{at_ms, authors, peers, stored, quota_warnings}`, `peers` with `{peer, stored, invalid, need, have}`,
    `more: true` when a session stopped at a limit or failed after storing entries, `error` (the first one; with
    `relay_only: true` when the peer is reachable only through a relay), or only `running: true` for a peer still
    syncing (or still being dialled). `GET /api/status` gives `syncing`: a round or a peer's sync is running.
  - A receiver stores only what it asked for: the asked entries, the `device` and `revoke` entries of their authors
    (at most 1,000 per author per answer, inserted first), and the small blobs those reference, each once the entry
    that references it is held (a keep list also when its `revoke` already was), never for an entry whose signer it
    does not know. Anything else in an answer is left out.
- **`/szn/recs/1`**: `Find {pcm_ids | toc_ids, authors_first?: [key], cursor?}` returns entries (any author) that
  mention them, at most 200 per response, plus a cursor and the device and revoke entries they need. Entries by
  `authors_first` come first, then the responder's own trusted authors; a node sends its first 10,000 followed
  authors there. The answer is built as for `Get`, and the cursor follows the last entry sent. Receivers keep only
  the entries that mention an asked `pcm_id` or `toc_id`, with what they need, as for `Get`, and count them like
  synced ones (§6). They keep the entries by authors outside their replicated feeds in a cache (LRU, 30 days, size
  setting) and keep them only when the user acts on them (follow, download, import): a download keeps its record,
  and once their author is replicated (a follow) they join the feed. A feed the node stops replicating is not cached:
  it goes at once (§6). The cache counts its entries' bytes and stored small blobs, and 128 bytes per recorded
  invalid ID; it is pruned to its size after each peer's answers. Within a sync (`Get` answers), entries of an
  author not replicated are not taken.
- **Stored blobs.** Once a day the node deletes the stored blobs (not library files) that nothing has referenced
  since a day after they were last stored: a blob stays while it is a file of a release the node holds (cached ones
  included), a picture in such a release's tags snapshot, an avatar, a keep list, or a blob a pending entry waits for.
- **`/szn/have/1`**: `Have {version?, pcm_ids, blobs?}` returns:
  - per track, complete or a bitmap of the pieces the peer can serve;
  - per blob, held or not;
  - when `version` is given, up to 30 other peers known to serve it (peer ID and at most 16 addresses, only those
    the asker keeps under the rules for peers from `Have` answers below).
- **`/szn/audio/1`**:
  - `Outboard {id, offset, len}`, with `id` a `pcm_id` or blob hash and `len` ≤ 4 MiB, returns `{size, data}`:
    the length of `S` (or of the blob) and bytes `[offset, offset + len)` of the outboard.
    - The receiver fetches the whole outboard from one peer and checks its root against `id` with that `size`.
    - It then checks `size` against the record (`16 + frames·fs`) or the blob's `size`.
    - The outboard's nodes do not prove `size`, so on a mismatch the receiver asks that peer for the last piece of data
      of that `size`. A track's piece is decoded as a track of `(size − 16) / fs` frames in the record's format or,
      since that format may be what is wrong, in another format v1 accepts (§2) at the record's rate whose whole frames
      make `size` (16-bit stereo, 24-bit stereo, 16-bit mono, 24-bit mono, in that order). If the piece checks out
      against the outboard, the record is wrong and the download fails. If it fails its checks, or `size` fits no track
      of those formats, the peer is dropped for the rest of the download and the outboard is fetched from another. If
      the peer gives no piece (`busy`, `not_found`, a refusal, a failed request), it is dropped and asked again 5
      minutes later.
  - `PieceAudio {pcm_id, k}` returns `{first_frame, flac}`, a complete FLAC stream such that:
    - `f0 − 65535 ≤ first_frame ≤ f0`;
    - the stream decodes to m frames with `f1 ≤ first_frame + m ≤ f1 + 65535`;
    - its STREAMINFO rate, bits and channels equal the record's (total samples and MD5 may be 0).

    The first FLAC frame may carry any frame or sample number, so senders can pass original FLAC frames through
    without re-encoding. The receiver:
    1. checks STREAMINFO;
    2. stops and rejects once the limits are exceeded;
    3. places the decoded frames at byte offset `16 + first_frame·fs` of `S` (the header comes from the record);
    4. cuts `[b0, b1)`;
    5. checks the piece against the outboard.
  - `PieceBlob {hash, k}` returns `{data}`, the raw bytes of blob piece k.
- **`/szn/blob/1`**: `Get {hash}` returns the bytes of a blob of at most 1 MiB, checked against the hash. Larger
  blobs use `Outboard` and `PieceBlob`. A peer that announces a version serves every blob of the records it holds for
  that version.
- Downloaders serve verified pieces from their download store at once (stored as the `first_frame` and FLAC stream
  received, served without re-encoding), and from the finished files afterwards.
- From its library a node serves (pieces, outboards, blobs, `Have` answers, announces) only the tracks and files of
  library folders shared now. The copies it keeps (the materialised track cache, the outboard cache, the inflated ZIP
  members) are served only while a shared folder holds the track or file, and are dropped when a folder is un-shared
  or removed. Playback and rebuilds read every library folder.
- A peer that sends data failing verification is dropped for the rest of the download.
- A stream that fails once the request's timeout has passed (the responder gave up first) is a timeout. Requests to
  a peer that time out together count as one round. After a round the peer is backed off a quarter of the timeout
  (30 s for `/szn/audio/1`), doubled after each further round, and takes fewer `/szn/audio/1` and `/szn/blob/1`
  requests at a time (2, then 1). Data from it that passes its checks starts its count over; the third round in a
  row drops it, and 5 minutes later the download asks it `Have` again and sends it one request at a time (one more
  round drops it again). What timed out is not asked of that peer again while another peer holds it. A resumed or
  restarted download gives dropped peers a new chance. A request still unanswered a minute past its timeout (one
  waiting for a connection that never comes) fails as a timeout. Requests go only over a direct connection that
  carries the protocol (a group's node: one the group lets it on).
- The upload rate holds back only `/szn/audio/1` and `/szn/blob/1` answers; answers of the other protocols go at once
  and do not count against it. An uploader under its upload rate answers `/szn/audio/1` and `/szn/blob/1` requests
  `busy` at once while the answers already waiting for the rate take more than 30 s, and when an answer would go out
  only after its request's timeout (counted from the request's arrival) once those and its own bytes are sent, so that
  askers hear `busy` rather than time out.
- **Peers from `Have` answers**: a downloader takes at most 30 peers from one answer and 200 per download (those it
  dropped included), and the first 16 addresses of each. It keeps public addresses, DNS names and relay circuits through
  a relay at a public address; loopback ones only when the answering peer is connected directly over loopback (this
  machine); never private ones (peers on one LAN find each other through mDNS). An address goes into the address book
  only for a peer the node has no address for. First contacts with such peers follow a budget per node, 16 at once and
  then 2 a second; one that cannot be reached three times in a row (retried after 5 s, then 10 s) is dropped for the
  download.

**Limits** (fixed, not settings):

| What | Limit |
|---|---|
| request size | 1 MiB |
| response size | 10 MiB (`PieceAudio`, `PieceBlob` and `Outboard` responses: at most 4 MiB of `flac` or `data`, plus at most 256 bytes of CBOR around it; `/szn/group/1`: 1 MiB) |
| timeout, `/szn/audio/1` | 120 s |
| timeout, other protocols | 30 s |
| requests in flight to one peer | 4 per protocol (`/szn/audio/1` and `/szn/blob/1`: 2 after a timeout round, 1 after two) |
| timeout rounds in a row before a peer is dropped for a download | 3; asked again 5 minutes later |
| answers waiting for the upload rate | 30 s of sending; past it, or when an answer would go out past its request's timeout, `/szn/audio/1` and `/szn/blob/1` requests are answered busy |
| peers taken from `Have` answers | 30 per answer, 16 addresses each, 200 per download (dropped ones included) |
| first contacts with peers from `Have` answers | 16 at once, then 2 a second, per node |
| inbound requests served at once per peer | 8; more are refused as busy |
| inbound requests of one peer from their arrival until the answer is sent or fails | 32; more are refused as busy |
| answers not yet sent, all peers together | 256 MiB; requests are refused as busy once less than 4 MiB of it is left, and an answer that would go over it is replaced by `busy` |
| streams open on one connection, per protocol, both ways together | 32; more inbound streams are dropped |
| connections to one peer | 8 |
| inbound connections | 2,048 open, 128 being set up |
| `Get` | 1,000 entry IDs |
| feed sessions a responder keeps | 8 per peer; 1,024 in all; their sets 256 MiB in all |
| feed session (initiator) | 10,000 reconcile rounds; 400,000 IDs to fetch learned; 10 minutes |
| one peer's feed syncs of a round | 30 minutes |
| items in a list of a message | 10,000; a session's `types`, a `Have` response's `peers` and each peer's addresses: 64; a `/szn/group/1` message's `entries`: 256 |
| whole decodes per asking peer (an `Outboard` not computed yet, a `PieceAudio` of a track that cannot be read in place and is not in the track cache, a `PieceBlob` of a deflated ZIP member not inflated yet) | 1 at a time; the others wait for it, at most the `/szn/audio/1` timeout, then are answered busy |

**Upload slots** (setting, default 8 peers) and the upload rate (setting) apply to `/szn/audio/1`:
- A request takes a slot only when the node holds what it asks for; the others are answered (`not_found`) without
  one.
- A peer keeps its slot 3 s after a request that was served, so that a downloader between requests is not pushed
  out; after one that was not, the slot is free at once.
- Peers count by address: an IPv4 address exactly, an IPv6 address by its /64. A peer connected only through a relay
  counts as the relay's address (as in the record store, §8): its own address is not known, and the peers behind one
  relay share its slots.
- One address alone may hold every slot. While every slot is taken and an address with less than its share (the
  slots divided by the addresses holding a slot or waiting) has been refused one in the last 3 s, the address furthest
  over its share gives one up: a lingering slot at once, else one that takes no more requests and, once those in
  progress end, is kept 3 s for the waiting address.

## 10. Local files, downloads and API

- Config: `$XDG_CONFIG_HOME/sazanami/config.toml`; data: `$XDG_DATA_HOME/sazanami/` (SQLite, device keys, blobs,
  outboard cache, materialised track cache, download store). On macOS both are in `~/Library/Application
  Support/sazanami/`. On Windows the config is `%APPDATA%\sazanami\config.toml` and the data
  `%LOCALAPPDATA%\sazanami\` (the local profile, not the roaming one a domain copies at every logon). On Android
  both are the folder `node` in the app's own storage that is never backed up (`Context.getNoBackupFilesDir()`: the
  device keys must not reach the user's cloud backup; Android's own backup takes only the app's backup file, Backups
  below), never on shared storage, and there is no portable mode; work
  files (`TMPDIR`) go in its `tmp/`. Every command takes `--data-dir` for tests and multiple local nodes; with it, the
  config is `config.toml` in that folder (or `--config <file>`).
- **Portable**: when a file named `portable` is beside the running program (`szn` or `sazanami`, its folder as the
  system reports the running executable), the default data folder is `data` in that folder, the config is
  `data/config.toml`, the default download dir is `<data dir>/downloads`, the root key file `szn init` writes goes in
  that folder (not the home folder), and the desktop app keeps its own settings in `data/app/` (INI files, with Qt's
  compiled QML cache in `data/app/qmlcache/`). `--data-dir`, `--config` and their variables still win. The Windows
  portable zip has the file. It runs from a FAT or exFAT drive too (most USB sticks), where its key files cannot be
  private (below).
- The data dir must be on a local file system. At start the daemon checks and refuses to run on a network file
  system: on Linux NFS, SMB/CIFS or a FUSE network file system (the type in `/proc/mounts`), on macOS a file system
  not marked local, on Windows a network drive (a mapped drive letter or a `\\server\share` path). Library folders
  may be on network mounts.
- `szn init` writes the root key to a separate file the user is told to move offline (optionally passphrase-encrypted,
  §5), prints its recovery words once (§5), and authorises a first device key with no label. Key files are private
  (below).
  `szn init --recover` writes the root key file back from the words and sets the node up with it; `szn init
  --root-key <file>` sets it up as one more device of an existing identity. Either takes `--backup <file>`, a backup
  file (Backups, below) restored into the new node.
- **Identities**: the identity `szn init` set up is the node's main identity (`meta` key `identity` in the store); it
  cannot be changed. More identities are added with `szn identity new` (a new root key, its words, and a device key)
  or `szn identity join` (an identity made elsewhere: the node makes a device key for it; with `--root-key` or
  `--recover` the CLI also signs its `device` entry, after checking that the device key the daemon names is the one
  in `identities/<szn1…>.key` of the data folder, otherwise the root key holder adds it with `szn device add`).
  Each identity has its own device key in `identities/`, listed in the store's `identities` table. The main
  identity's follows drive browsing, search, ranking and downloads, with every identity of the node counted as
  followed (§6); every identity's feed is replicated without a quota, announced (`szn/v1/feed`, and `szn/v1/toc` and
  `szn/v1/version` for its records) and kept. A node signs as an identity only while its device key for it has a
  valid `device` entry and no `revoke`; otherwise it refuses with a message saying it waits for the root key holder,
  or that the key was revoked.

### User folders

The **user's folders** are the library folders, the download dir, group folders (§13), the folders and ZIPs imported
from, and the `--to` folder of a download. On Linux, macOS and Windows they are plain paths. On Android the app never
asks for access to all files: it reaches them through the system's document providers (the Storage Access
Framework).
- The user picks each folder with the system's folder picker, any folder below a volume's root; the app keeps a
  read and write grant for it that lasts across restarts (a persistable URI permission). The system's list of these
  grants is the app's list; nothing else keeps them. A folder inside a granted one (group folders in the download
  dir) needs no grant of its own.
- Only folders of the device's own storage provider (`com.android.externalstorage.documents`: shared storage, SD
  cards, USB drives) are accepted. Another provider's folder (a cloud drive, a network share an app offers) is refused
  with a message, as is the root of a volume (the picker itself refuses the roots of shared storage and SD cards, and
  the top `Download` folder).
- A folder is named by the path it has on the device, which the provider's document ID gives: `primary:Music` is
  `/storage/emulated/<user>/Music`, `<volume UUID>:Music` is `/storage/<volume UUID>/Music`. The library index, the
  API and the settings keep these paths, as on the desktop.
- At start the app installs the granted folders; a folder of the node (a library folder, the download dir) that no
  grant covers any more (the app's data cleared, the folder renamed or deleted by another app, an SD card formatted
  again) is offline with its index kept, as a missing folder is, and the app asks for it again. The node starts all
  the same; a download into an offline download dir fails, naming the folder.
- A ZIP or a key file the user picks alone (an import, `--root-key`, the root key file `szn init` writes) is read or
  written through the picked document; the folder holding it is not granted.
- Nothing tells of changes below a folder there, so `watch` does not apply: the library folders are rescanned when
  the app comes to the foreground and in full every `rescan_minutes` while the node runs, and the node scans what it
  writes itself. The rescan at the foreground is quick: a folder that held no other folder at the last scan, and whose
  own modification time has not changed since, is not listed again and keeps its index (a file changed in place, with
  no file added, removed or renamed beside it, waits for the next full rescan).

### Data folder and settings

| File | What |
|---|---|
| `store.sqlite` | entries, blobs, library index, follows, limits per author (§6), trust, notes, unknown-author cache (SQLite in WAL mode, with `store.sqlite-wal` and `store.sqlite-shm` next to it while the daemon runs) |
| `identities/<szn1…>.key` | this node's device key for each identity it holds, named by the identity key (private) |
| `api.token` | the API token (private) |
| `daemon.lock` | locked by the running daemon: one daemon per data folder |
| `api.json` | `{addr, pid, instance}` of the running daemon's API, for the CLI and the app (Local API, below) |
| `daemon.log` | the output of a daemon the desktop app started (appended) |
| `downloads.json` | the unfinished download jobs (below) |
| `facts.pending` | the record whose logs the background check is on, and how many times it started on it (§7, Log checks) |
| `net/` | the peer key, peer cache, DHT record store and the download store (`downloads.sqlite`, `downloads/<id>/`) |
| `groups/<id>/net/` | each private group's node: its peer key, peer cache, listen ports and download store (§13) |
| `cache/tracks/`, `cache/outboards/`, `cache/members/` | the materialised track cache, the outboard cache, and deflated ZIP members inflated once for range reads |
| `tmp/` | work files |

**Private** files (key files, the root key file `szn init` writes, `api.token`) and folders (the data folder and the
folders it makes in it) are created so that only their owner can read them: on Unix mode 0600 for files and 0700 for
folders; on Windows a protected access list (nothing inherited from above) giving full access to the user, SYSTEM and
the Administrators group, inherited by what a folder holds (what a user's profile folder has). A key file other
users can read is refused with a message saying how to fix it: on Unix any group or other permission bit; on Windows
an access list entry for anyone else, or no access list at all (a FAT or exFAT drive, such as most USB sticks).
The one exception is a portable install (above) reading a key file on a file system that cannot keep files private,
FAT or exFAT: on Windows a volume without persistent access lists, on Linux a `vfat`, `msdos` or `exfat` mount (as
`/proc/mounts` names it), on macOS an `msdos` or `exfat` one. Whoever holds such a drive can read every file on it
anyway, so the key file is taken as it is, and at start the daemon writes one line in its log (`daemon.log` when the
app started it) saying the keys in its data folder are readable by anyone with the drive; the app says nothing. A key
file other users can read on any other file system is refused, portable or not.

Settings (`config.toml`, every key optional; an unknown key is an error):

| Key | Default | What |
|---|---|---|
| `api_listen` | `127.0.0.1:7740` | the API's address (`--listen` overrides it) |
| `api_host_names` | none | extra names accepted in the Host header |
| `p2p_listen` | every interface, TCP and QUIC, any port | multiaddrs |
| `p2p_external` | none | addresses peers reach this node at that it cannot find out (a port forwarded by hand, or mapped to another port by a host): confirmed and tested (§8) |
| `bootstrap` | the built-in list | multiaddrs with `/p2p/<peer id>`; `[]` for none |
| `net_profile` | `desktop`; `phone` in the Android app | the network profile (§8, Reachability): timers and DHT mode |
| `wifi_only` | on | on a metered network (as the Android app reports it: Network, below), serve nothing and hold downloads until the user allows them there |
| `mdns`, `upnp`, `relay_server` | on; off in the Android app | LAN discovery, router port mapping, relay server when reachable |
| `hole_punching` | on | turn relayed connections into direct ones (DCUtR) |
| `assume_reachable` | off | act as a DHT server before AutoNAT confirms (LAN, tests) |
| `announce_per_hour`, `announce_tick_secs` | 300, 60 (300 in the Android app) | announce budget (§8) and how often the announcer runs |
| `record_budget` | 1 GB | DHT record store disk budget |
| `upload_slots`, `upload_rate` | 8, none | peers served at once; bytes per second (0: no limit) |
| `download_dir`, `download_dir_shared` | the music folder + `Sazanami`, shared | where releases are rebuilt (`<data dir>/downloads` for a data folder given with `--data-dir`, and in a portable install; on Android `<data dir>/downloads`, inside the app and out of the user's sight, until the user picks one: the app asks at first start, suggesting `Music/Sazanami`); `download_dir` also changes while the daemon runs (`szn download-dir <folder>`, `POST /api/settings`) |
| `download_keep_free` | 0 | bytes to leave free on top of what a download needs |
| `download_name` | empty: the original layout | the name template of folder downloads (Downloads, below) |
| `download_extras` | `auto` | which extras folder downloads write: `auto`, `none`, `all`, or kinds separated by commas |
| `download_embed_cover` | off | embed the release's cover in downloaded tracks that have no cover of their own |
| `sync_interval_secs`, `metered_sync_interval_secs` | 300, 900 | feed sync with connected peers and feed providers; the second on a metered network |
| `rescan_minutes`, `watch` | 60, on | library rescans; watching library folders for changes (not on Android: User folders, above) |
| `track_cache_bytes`, `outboard_cache_bytes`, `entry_cache_bytes` | 4 GiB, 1 GiB, 256 MiB | cache sizes (an eighth of `track_cache_bytes` holds inflated ZIP members; a member larger than that is read in place) |
| `download_apply_corrections` | off | the desktop app's default for applying the followed keys' corrections to a download (`get` takes `apply_corrections` itself) |
| `accuraterip` | on | ask the AccurateRip database when checking logs |
| `write_tag_fixes` | on | write the tag fixes made in the import review into the files too, not only into the record (§12) |
| `backup_auto`, `backup_dir`, `backup_keep` | off, none, 7 | automatic backup copies (Backups, below): on or off, their folder (an absolute path; `backup_auto` needs it), and how many of its own copies the daemon keeps there (at least 1) |
| `ffmpeg`, `ffprobe` | from `PATH` (none on Android: the app cannot run programs, so those formats are not read there) | for WavPack, APE, TAK and TTA |

These settings take effect at the next start: `api_listen`, `api_host_names`, `p2p_listen`, `p2p_external`,
`bootstrap`, `net_profile`, `mdns`, `upnp`, `relay_server`, `hole_punching`, `assume_reachable`, `announce_per_hour`,
`announce_tick_secs`, `record_budget`, `rescan_minutes`, `watch`, `track_cache_bytes`, `outboard_cache_bytes`,
`accuraterip`, `ffmpeg` and `ffprobe`. The others, changed with `POST /api/settings` (Local API, below), are used at
once.

### Downloads

- The download dir is a library folder (shared by default; a setting).
- `get <version>` rebuilds from the top-ranked record of that version; `--record <entry>` picks another.
- `get <target> [<track ID>…] [--track <N>]…` downloads some tracks only. The target is a version, a release entry or
  a track ID (`track:<pcm_id>`); the track IDs given (the target too, when it is one) and the `--track` numbers (`N`
  for track N of disc 1, `D.N` for track N of disc D) choose the tracks. Track IDs choose every place the track has
  in the record. With track IDs only, the record is one that holds them all (a visible one first). A track the
  record does not have is an error. Only the chosen tracks' pieces are fetched, with their tags (the snapshot) and
  the pictures embedded in them.
- Before starting, the daemon checks free space on the output folder's disk (on Android, the volume the folder is
  on). It needs at least 2 × the estimate + what the rebuild writes from what the node holds + 1 GiB, plus
  `download_keep_free`; otherwise the download is refused and nothing is written. So a release the node holds whole
  needs its own size + 1 GiB. A ZIP download needs the estimate + what is written from the library once more, as its
  files are written before they are copied into the ZIP beside them. The estimate counts what is fetched (0 when the
  node holds every track):
  - the sum of the fetched tracks' `orig.size` when all are present, else 0.7 × their PCM bytes;
  - plus the sizes of the files fetched (the extras written, the tags snapshot, embedded pictures).

  What the rebuild writes from what the node holds is counted per file, as the job's `size` is (a file's blob size,
  a one-track file's `orig.size`, else 0.6 × its PCM bytes): the audio files of the tracks the library holds (a file
  with fetched tracks too, by the held tracks' share of its frames), and the extras the node holds that the rebuild
  writes (not those left as they are at the destination).
- Piece state is kept in SQLite and the download store on disk. A restarted daemon resumes without fetching verified
  pieces again.
- `szn downloads` lists downloads with progress (and `waiting`, in words); `szn downloads cancel <id>` stops one and
  deletes its pieces and partial files. A running download can be paused (`POST /api/downloads/{id}/pause`): it stops
  asking peers, the pieces already verified stay, and it fetches nothing until it is resumed (`/resume`), which starts
  it again from those pieces, as after a restart. A paused download stays paused across restarts, and it can be
  cancelled. A download being rebuilt can be cancelled too: the rebuild stops at its next step, its staging folder is
  removed, nothing is placed, and its pieces are deleted (a cancel that comes while the files are renamed into place
  is too late: the job ends `done`).
- A download is a job in `downloads.json` with a number, the record, the version, the output folder, the options of
  `get`, its state, the tracks and files to fetch, and per-peer counts of pieces and bytes received. States: `running`
  (fetching; tracks and files already in the library, in files still on disk, are not fetched), `rebuilding`
  (everything is here; writing), then `done` (with the output path, the files written, those left as they were, what
  is missing and notes), `failed` (with the error) or `cancelled`; `paused` is a `running` job that fetches nothing.
  A restarted daemon picks up `running` jobs where they were, keeps `paused` ones paused and starts `rebuilding` ones
  again, unless two runs of the rebuild were cut short (the daemon died during them, perhaps for lack of memory; the
  job counts its runs in `rebuild_starts`, and a run stopped by an orderly stop does not count): such a job becomes
  `failed`, with an error that says so, its staging folder is removed and its pieces are left as for any failed job.
  When the rebuild is done, the folders written to (or the ZIP) are scanned into the library and the
  download's pieces are deleted. Only unfinished jobs (`running`, `paused`, `rebuilding`) are written to
  `downloads.json`; finished ones stay in memory until `POST /api/downloads/clear` or the daemon stops. Each write is
  synced before the file is replaced. A job is written when it is added, when its rebuild starts (with its staging
  folder and `rebuild_starts`) and when its state changes otherwise; its counts of pieces and bytes and the state
  `rebuilding` are written with its next write (until then the file has it `running`: a restart finds its pieces all
  there and rebuilds it). A failed job's pieces stay in the download store while it is listed (a new `get` of the
  release uses them); they are deleted when a new `get` of the release is done, when the job is cancelled (a failed
  job can be) or cleared, and at start the daemon deletes every download no job has (those of jobs that ended before
  the stop). Job numbers keep counting up while the daemon runs and start again after the highest unfinished one.
- The tags snapshot normally arrives with the record (it is a small blob, §9). When the node does not hold it, `get`
  fetches it first (waiting up to 2 minutes; without it, names come from the record's fields and the download
  fetches it). Pictures embedded in the chosen tracks that are not among the release's files have no size in the
  record: `get` fetches them whole first (at most 1 MiB each, waiting up to a minute); those not found are listed as
  missing.
- `get` writes a folder, also of a release published as a ZIP; `--to <dir>` writes elsewhere than the download dir.
  `--zip` writes the release as one ZIP, as published: `<container.zip>` with its top folder `container.root` (or
  none), or for a folder release `<folder>.zip` (the folder name cut at a character boundary to fit in 255 bytes)
  with the top folder `<folder>`. A ZIP is written whole: `--zip` with a name template, a choice of tracks,
  `--extras`, `--no-extras`, `--skip` or `--embed-cover` is refused, and the `download_*` settings do not apply to it.
- The default layout is the original one: the folder `<folder>` (a ZIP release: the record's `folder`, the ZIP's
  name without `.zip`) with the release's paths and file names.
- `--name '<template>'` (default: the `download_name` setting; `--name ''` gives the original layout) lays the tracks
  out by a **name template**: each track file's path below the output folder, without its extension (`.flac` is
  added). Examples: `%label%/%artist% - %album%/%tracknum%. %track%`, `some_static_folder/%artist% - %track%`.
  - Placeholders (any case): `%artist%` (the track's), `%albumartist%`, `%album%`, `%track%` (the title),
    `%tracknum%` (at least 2 digits), `%disc%`, `%label%`, `%catalog%`, `%date%`, `%year%` (the first four digits of
    the date). Another `%name%` is an error that lists these.
  - Values come from the track's tags in the snapshot (corrected only with `--apply-corrections`), else the
    record's fields: `ARTIST`, else the track's `artist`, else the release's; `ALBUMARTIST` or `ALBUM ARTIST`, else
    the release's `artist`; `ALBUM`, else `title`; `TITLE`, else the track's `title`; `TRACKNUMBER` (without a
    `/total`), else the track's `n`; `DISCNUMBER`, else the disc's `n` on releases of several discs, else empty;
    `LABEL`, `ORGANIZATION` or `PUBLISHER`, else `label`; `CATALOGNUMBER` or `CATALOG`, else `catalog`; `DATE` or
    `YEAR`, else `date`. The tracks of an image file take `%track%` and `%tracknum%` from the record. A tag of
    several values gives them joined with `, `. Tag bytes that are not UTF-8 are read as Shift_JIS when they decode
    as such.
  - `/` and `\` in the template separate folders. A value never makes a folder: each folder and file name is mapped
    by the name mapping below (a `/` or `\` in a value becomes `／` or `＼`). Text between single quotes is taken
    as it is (`''` is a quote), so `'[x]'` writes brackets.
  - `[...]` is an optional part: it is left out when a placeholder directly inside it is empty, so
    `[%label%/]%artist% - %album%/…` leaves no folder when there is no label. Outside brackets an empty value is an
    empty string. Folder names left empty (or only dots and spaces) are dropped; a file name left empty becomes
    `Track NN`. A name that starts with `.` has that `.` made full width (`．`), as the library skips hidden names;
    so have the album folder `<folder>` (or `<artist> - <title>`), the ZIP's name and the image of `--layout image`.
  - Every path is checked by the path rules below, and two files at one path (after case folding) are refused, before
    anything is fetched; for two tracks the message suggests `%disc%` or `%tracknum%`.
- The **album folder** is the original folder in the default layout, and otherwise the deepest folder that the
  template puts every track of the release in (worked out for the whole release, also when only some tracks are
  downloaded; the output folder itself when there is none). It is the album's **own** folder in the default layout,
  or when one of its folder names has text from `%album%` or `%catalog%`; a fixed folder such as
  `some_static_folder/` is not.
- **Extras** are the release's files other than the audio: log, cue, playlist, cover, scan, booklet and other files.
  They are written byte for byte at their release paths below the album folder; a cue is not changed when the tracks
  were renamed. By default (`download_extras` = `auto`) all of them are written when the album folder is the album's
  own, also for one track, and none otherwise. `--extras <kinds>` (comma-separated: `log`, `cue`, `playlist`,
  `cover`, `scan`, `booklet`, `other`, or `all`, `auto`) picks kinds, `--no-extras` gives the tracks only, and
  `--skip <glob>` (repeatable) leaves out the extras whose release path matches: a glob without `/` (`*.m3u`,
  `Cover.jpg`, `Scans`) is matched against each name in the path, one with `/` (`Scans/*`) against the path and each
  of its folders; `*` and `?` stay within a name, `**` crosses folders, case is ignored.
- The node keeps a list of the extras downloads write (their BLAKE3 and size, in the store; recorded before they are
  written, by every download: any layout, `--to`, `--replace`, `--zip`, some tracks only, and files added when
  missing ones arrive). The library scan indexes a file with those bytes as a non-audio file, hashed only, whatever
  its name and wherever it is in the library (moved, renamed, or a ZIP member): it is never read as audio (no
  format detection, tag reading, cue matching or decoding, so no external decoder), never sliced, and never becomes
  a track, and a cue sheet among the extras is not used to slice other files. A file changed afterwards (other
  bytes) is the user's own and is read as usual. Bytes the library already holds as an audio file with tracks are
  not added to the list, so that a record cannot hide the user's own files. The download's tracks are FLAC the node
  wrote and checked, and are read as usual.
- `--embed-cover` (default: the `download_embed_cover` setting; `--no-embed-cover`) embeds the release's cover (the
  first file of role `cover`) as a front-cover PICTURE (type 3, MIME type from its bytes, width and height read from
  the image, first among the pictures) in each audio file that has no front cover of its own; those that have one
  keep it. The user is told; a cover not found is listed as missing.
- The destination folder may already exist. A file already there with the same bytes is left as it is; one with
  other bytes is an error unless `--replace` is given (for an extra, this is checked before it is fetched).

### Rebuilding the release

- Output goes to the output folder in the layout above, or to `<container.zip>` with `--zip`. Nothing appears there
  until it has been written and checked. Files are written in a **staging folder** made for each run in the output
  folder (the download dir or the `--to` folder, so that the final rename stays on one file system):
  `.szn-<32 hex digits>`, a name from the system's random source that must not exist yet, mode 0700 on Unix (on
  Windows it inherits the output folder's access list, which a private one would leave on the files moved out of
  it). Each file in it is created new (`<i>.part`; never through a link: `O_EXCL` and `O_NOFOLLOW` on Unix,
  `CREATE_NEW` on Windows). The staging folder is removed with what it holds when the run ends, after an error or a
  cancel too; one left by a run that did not end (the daemon died) is removed before the job's next run (its name is
  kept in the job). For a folder, once every file is written and every audio file checked, each is compared with
  what is at its path, looked at without following a link (a regular file with the same bytes: left as it is; other
  bytes, a link or anything else: an error unless replacing, and then no file is placed), and renamed into place. A
  destination below a mount point (another file system) is copied beside it under a random name, created new, then
  renamed. Folders below the output folder that are links are refused: files are never placed through one. Folders
  made for files that were not written are removed. A ZIP is built in the staging folder and renamed into place; a
  ZIP already there with the same bytes is left as it is, one with other bytes is an error unless replacing (a
  rebuild run again when missing files have arrived).
- On Android (User folders, above) the provider has no modes, links or mount points below a volume, no way to create
  a file that fails when the name is taken (it picks `name (1)` instead) and no rename over a file. There the
  staging folder and each `<i>.part` are created through the provider and the name it returns is checked (another
  name: what it made is deleted and the run fails); the staging folder holds an empty `.nomedia` file, so that the
  system's media index skips the partial files. A file is placed by a rename to its final name inside the staging
  folder, then a move into its folder, which fails if a file of that name is there. Replacing a file is a swap, not
  one atomic step: a journal in the data folder names the folder, the file and two hidden names (`.szn-new-<random>`,
  `.szn-old-<random>`, 16 hex digits); the new file is moved into the folder under the first, the old one renamed to
  the second, the new one renamed to the file's name; then the old one is deleted and the journal removed. Between
  the two renames no file has the name for a moment; a swap cut short (the app killed) is finished, or undone when the
  new file is not there, from the journal when the folder is next installed, before anything else uses it.
- A ZIP gets the top folder `container.root` when the record has one, and none otherwise, and a folder entry for
  every folder, members in name order. Audio, covers, scans and booklets are stored; logs, cues, playlists and other
  files are deflated.
- Audio is written as FLAC with the snapshot's vendor string, comments in order, pictures and CUESHEET block
  re-embedded. The VORBIS_COMMENT and PICTURE blocks are written directly from the snapshot bytes. A track or image
  file whose path does not end in `.flac` (a WAV, APE or WavPack rip) is written as FLAC at that path with the
  extension `.flac`, and the user is told; an image's cue sheet is written as published, so it still names the old
  file. A file the snapshot has no tags for gets tags made from the record (TITLE, ARTIST, TRACKNUMBER, ALBUM,
  ALBUMARTIST, DISCNUMBER on releases of several discs, DATE, CATALOGNUMBER, LABEL), and the user is told.
- The audio read for each track must hash to its `pcm_id`. Each written file is then decoded, and every track's
  `pcm_id` and the file's STREAMINFO MD5 checked, before the download is reported done.
- Pictures embedded in a FLAC file are held whole while it is written. A picture is embedded only when its PICTURE
  block fits FLAC's limit (2^24 − 1 bytes) and the file's pictures, the cover embedded by `--embed-cover` included,
  total at most 32 MiB; the others are listed as missing (`picture N (too large)`, `cover to embed (too large)`). The
  files written at once hold at most 64 MiB of pictures; the others wait. Other files (scans, booklets, covers, logs)
  are copied a piece of 1 MiB at a time, and a blob over 1 MiB is never held whole when a finished download moves it
  into the node's store or when it is served.
- `--layout image` writes the image as defined in §3. For a track-layout rip it writes each `cd` disc as one FLAC
  file, `<artist> - <title>.flac` (` (Disc N)` added on releases of several discs, ` (image i)` when the name or its
  cue's is taken) in the folder of the disc's first track, with a cue of the same name generated from the tracks'
  `frames` (§3: the record's lengths, not the TOC; track 0 becomes track 1's INDEX 00; a position not on a sector
  boundary is rounded down, and the user is told), and says so. The image's tags are the snapshot's for the first
  track after track 0, without TITLE, TRACKNUMBER, TRACKTOTAL, TOTALTRACKS and ISRC, with ARTIST set to the album
  artist and no CUESHEET block; track corrections are not applied to it.
- With a name template, a record image disc is written whole at its record path below the album folder, and
  `--layout image` writes the image and its cue by their names in the album folder. Tracks chosen from an image
  disc are each written as a FLAC file of their own, with the image's tags without the track fields above (and no
  CUESHEET block), TITLE and TRACKNUMBER from the record and the track's corrections; the template places them, or
  without one `NN. <title>.flac` in the image's folder. `--layout image` with a choice of tracks is refused.
- When the record has no folder or paths, files go to `<artist> - <title> [<catalog>]/NN. <title>.flac` (no
  ` [<catalog>]` without a catalog, `Disc N/` folders on releases of several discs, `Track NN` for a track without a
  title, the image name above for an image disc), with characters mapped as below.
- With "apply corrections" on, followed keys' `metadata` notes replace the matching tags (§5): a corrected comment
  takes the place of the first comment of that name, and an empty value deletes it.
- Blobs not found: write what is available, list what is missing (a file, the audio of a track, a picture embedded in
  an audio file), keep looking in the background, add files as they arrive.

### Path rules

For anything taken from a record (record validity, §5):
- UTF-8 in NFC, `/` separators, relative;
- components non-empty, not `.` or `..`;
- no control characters (U+0000–U+001F, U+007F) and none of `\ : * ? " < > |`;
- no component that is a Windows reserved name (CON, PRN, AUX, NUL, COM1–COM9, COM¹–COM³, LPT1–LPT9, LPT¹–LPT³,
  any case, with or without an extension), and none ending in `.` or a space;
- at most 255 bytes per component and 1024 bytes per path;
- no two paths of one record equal after NFC and Unicode default (full) case folding, and none a folder of another
  (`a` with `a/b`); the tracks of one image disc share their image's path (§5).

`folder`, `container.zip` and `container.root` are single components.

At import, and for fallback names, each name (one component) is mapped to meet these rules, in this order:
1. control characters are removed;
2. NFC (after step 1, so that removing a control character cannot leave a name out of NFC: `e` U+0001 U+0301
   becomes `é`);
3. `\ : * ? " < > | /` become their full-width forms `＼ ： ＊ ？ ＂ ＜ ＞ ｜ ／`;
4. the name is truncated to 255 bytes at a character boundary;
5. trailing dots and spaces are removed;
6. a reserved name gets `_` after its reserved part, before the first dot (`CON` → `CON_`, `con.txt` → `con_.txt`);
7. if step 6 made the name longer than 255 bytes, steps 4 and 5 are applied again;
8. a name that is empty after these steps (`...`, or only control characters) becomes `_`.

A ZIP member name that is absolute (a leading `/` or `\`, or a drive letter such as `C:`) or contains a `..`
component is refused, and the importer says so; in member names `\` separates components like `/`. Names without the
UTF-8 flag (bit 11) are decoded with one encoding for the whole archive: ASCII when they all are, else UTF-8 when
they all are valid UTF-8, else Shift_JIS (CP932) when it decodes them all and they hold a double-byte character,
else the detected GBK, Big5, EUC-KR or EUC-JP when it decodes them all, else CP437. The member is read by its raw
name.

Local file names, the same rules on Linux, macOS and Windows, so that the same files give the same record anywhere:
- A record path is joined to a local folder component by component, with the system's separator (`\` on Windows).
  The rules above make every component a valid name on all three systems, and no two paths of a record the same
  file on a file system that ignores case (Windows; macOS by default) or Unicode normalisation (macOS).
- At import, local names are read as text, then mapped by the steps above. On Linux and macOS a name is bytes: the
  names of a folder release are decoded like ZIP names without the UTF-8 flag (one encoding for the release, UTF-8
  when they all are). macOS names stored decomposed (NFD, as HFS+ does) become NFC by step 2. On Windows a name is
  UTF-16, taken as it is, except that a lone surrogate (which Windows allows) becomes U+FFFD; `\` and `/` both
  separate folders. On Android names come from the provider as text (UTF-16), as on Windows; a name on the disk that
  is not UTF-8 cannot be named through the provider and is skipped, and the scan says so. Shared storage and SD cards
  ignore case, as Windows does.
- The library index (local, never sent) keeps each local path exactly, so that any file is found again: its bytes on
  Linux and macOS, WTF-8 (UTF-8 extended to lone surrogates) on Windows.
- Windows' 260-character path limit does not apply to Sazanami: longer paths are opened with the `\\?\` prefix.
  Other programs may not open them unless Windows' long paths are turned on (the `LongPathsEnabled` setting).

### Local API

- HTTP on 127.0.0.1 by default. `--listen <addr>` allows LAN use, with a warning that the token crosses the network
  unencrypted.
- Every request needs the token from the data folder (`api.token`): a request proof made with it (what the `szn`
  command and the app send; the token itself never leaves them), or the token in an `Authorization` header (other
  clients). There is no other way in (no cookie, no login link) and no web page. An answer to a request with a proof
  carries the daemon's proof, and the `szn` command and the app take no answer without it.
- Requests that change state must have a JSON content type.
- The Host header must be `127.0.0.1:<port>`, `localhost:<port>`, `[::1]:<port>` or a configured name. No CORS
  headers.
- The `szn` command and the app reach the API directly: they ignore the proxy settings of the environment
  (`http_proxy`, `HTTPS_PROXY`, `ALL_PROXY` and the like), which are for the internet.

Details:
- The token is 32 random bytes in hex, made by `szn init` (`api.token`). A client may send it in `Authorization:
  Bearer <token>`.
- `api.json` holds `{"addr", "pid", "instance"}`: `instance` is 16 random bytes in hex, new at each daemon start. The
  daemon writes the file once it listens and removes it when it stops; at start, once it holds `daemon.lock` and
  before it listens, it removes one left by a daemon that did not stop cleanly.
- Request proof: `Authorization: SznProof t=<t>,n=<nonce>,p=<proof>`, with `t` the client's time in ms since the Unix
  epoch (decimal), `nonce` 16 random bytes in hex (lower case), and `proof` 32 bytes in hex:
  `BLAKE3-keyed(K_req, F(instance) ‖ F(t) ‖ F(nonce) ‖ F(method) ‖ F(host) ‖ F(target))`, where `K_req =
  BLAKE3-derive_key("sazanami local API 2026 request proof", token)` (the token as its 64 hex characters), `F(x)` is
  the UTF-8 bytes of `x` after their length as 8 bytes big-endian, `t` and `nonce` are written as in the header,
  `method` is the HTTP method (`GET`, `POST`), `host` the Host header sent (lower case) and `target` the path with its
  query, as sent. The daemon takes a proof only for its own `instance`, Host, method and target, only when `t` is
  within 5 minutes of its clock, and only once (it remembers the nonces of the last 10 minutes, at most 2^20; past
  that it answers 429). A proof made for a daemon that has stopped is no use with the next one.
- Answer proof: every answer to a request whose proof matches (refusals included) has the header `Szn-Answer:
  <hex>` = `BLAKE3-keyed(K_ans, proof ‖ status)`, with `K_ans = BLAKE3-derive_key("sazanami local API 2026 answer
  proof", token)`, `proof` the request proof's 32 bytes and `status` the HTTP status as 2 bytes big-endian. The `szn`
  command and the app refuse an answer without it, saying the program answering on the port is not this node's
  daemon (the app then reads `api.json` again). So a program that listens on the port of a daemon that died gets
  nothing it can use to reach a daemon, and cannot answer in its name.
- Answers: 421 for a wrong Host, 401 without the token or with a proof that is malformed, does not match, is too old
  or was used before, 429 when the daemon remembers too many proofs (above), 415 for a request that changes state
  without `Content-Type: application/json`, 503 for network operations while the network is not running, 404 and 405
  for an unknown route or method, 400 for a request that fails (a body or ID the route cannot take included), each
  with `{"error": "<message>"}`. Every other answer is JSON too (`/api/image`, `/api/blobs` and `/api/play` excepted).
- IDs in paths and bodies are full hex IDs or prefixes of at least 8 characters the node knows; keys are `szn1…`
  keys or follow links. An entry the store holds but not as valid (pending, signed by a revoked device, invalid,
  refused) is shown only by `entry <id>`, with its status; `show`, `retract` and `--supersedes` refuse it.
- `as` (a body field, or `?as=` on a GET) picks the identity a request acts as, on the routes marked below: an
  identity of the node given by its `szn1…` key or follow link, the start of its fingerprint (4 characters or more,
  `szn1` optional), or its profile name (any case). Without it, the main identity. A name that picks no identity or
  more than one is refused (400) with the node's identities listed.
- `library add` scans the new folder in the background; with `--no-scan` it waits for the next full scan
  (`rescan_minutes`) or `library scan`. On a library folder already, it only sets whether the folder is shared (no
  scan; on the download folder, `download_dir_shared` too); un-sharing it, like `library remove`, drops the cached copies of its tracks and files (§9). Its answer has `added` (a new folder) and `changed` (a new folder, or its sharing changed). An import refuses
  a `set` it cannot apply before it starts.
- A file is indexed once, under the deepest library folder holding it. A library folder added inside another takes
  the index of what it holds at once, with no scan, and a library folder removed gives its index to the folder it is
  in (unless it sits in a hidden folder there). A scan of a library folder leaves out the library folders inside it,
  and drops what its index still holds below one of them, even when nothing else is left in it.
- An import's view has `sharing`, from the library folders as they are when it is read (the deepest library folder
  holding the release decides, as in scans): `null` when that folder is shared; `{folder, library: true}` when it is
  not; `{folder, library: false, others}` when no library folder holds the release, with `folder` the release folder
  (`others` 0), or the folder holding the ZIP, and `others` the files and folders directly in it besides the release
  (names starting with `.` left out).

Headers:
- Every answer carries `Content-Security-Policy: default-src 'none'; base-uri 'none'; form-action 'none';
  frame-ancestors 'none'`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY`,
  `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Resource-Policy: same-origin`, and `Cache-Control:
  no-store` unless the route sets its own.

The desktop app (`sazanami`):
- A client of this API like the CLI: it finds the daemon through `api.json` in the data folder (`--data-dir`,
  `SZN_DATA_DIR`) and sends request proofs made with `api.token` (never the token), with the CLI client's User-Agent
  (`szn-cli`), and takes only answers with the daemon's proof. It connects to the local node only, and it opens no
  browser.
- Start: when the folder has a node (`identities/`) but no daemon answers, the app runs `szn [--data-dir <dir>]
  [--config <file>] daemon` (the `szn` beside the app's binary, else from `PATH`), with its output appended to
  `daemon.log`, and waits up to 90 s for `api.json` to answer. On Windows it runs without a console window. From an
  AppImage (`APPIMAGE` and `APPDIR` set, and that `szn` inside `APPDIR`), it never runs the `szn` inside the image,
  which goes away when the app quits: it copies it to `<data dir>/bin/szn` (written to a temporary name, then renamed;
  not written when the bytes are the same) and runs that copy. On quit it stops that daemon (`POST
  /api/shutdown`, then a kill after 20 s); a daemon it did not start is left running.
- "Keep sharing when the window is closed" (an app setting per data folder, kept in the app's settings file, off by
  default; the first close of the window while connected asks "Keep sharing" or "Quit", and the answer becomes the
  setting, so later closes do not ask): closing the window leaves the local daemon running and notes in the app's settings that it did; the
  window hides to the tray icon (Open, Quit) where the desktop has one, else the app ends. The next start finds that
  daemon through `api.json` and connects to it, so there is never a second one. File → Quit (and the tray's Quit)
  stops the daemon the app started or left running, then ends the app; so does closing the window with the setting
  off. A daemon started another way (a service, `szn daemon` in a terminal) is never stopped by the app.
- File → Sync Now (F5) asks `POST /api/sync` (one sync round with the connected peers and the feeds' providers, the
  same as `szn sync`); the status line then says with how many peers and how many new entries, or that there are no
  peers to sync with. The node also syncs every `sync_interval_secs` and at once after a follow or a connect.
- macOS: File → Install Command Line Tool… links `/usr/local/bin/szn` to the `szn` inside the app bundle, asking for
  an administrator's password; the menu bar is the system's there. Other systems have no such item.
- The Library asks `/api/browse` with `kind=all&limit=24` for the start screen and a search, and with a chip for that
  kind a page at a time (`offset`, `limit` 60; tracks 200) as the view scrolls. What is shown is refreshed in place,
  matched by key (a release's `id`, a track's `pcm_id` with its release's `id`, a user's `key`, an artist's `name`),
  every 30 s while shown and after the app changes something. Pages are opened by the `id` the node gave: a version
  row's other record as `/api/release/{id}?record=<record>`, a version row without an `id` by its `version`. "Open
  folder" hands a release's local path to the desktop's file manager; the app opens no URL.
- First start: when the folder has no node, the app makes one with `szn --json [--data-dir <dir>] [--config <file>]
  init` (`--root-key-out <file>` for a new identity, `--recover --root-key-out <file>` from its words, or `--root-key
  <file>`; with `--backup <file> [--revoke-old]` when the user picked a backup to restore at the step after the words or
  the file, which they can skip), then starts the daemon as above; "Add an identity" runs `szn --json … identity
  new|join` the same way on the running node, and Settings → Backup → Restore a backup… runs `szn --json … backup
  restore <file> [--root-key <file>] [--settings] [--folders] [--revoke-old]` (from the words when no root key file) and
  shows its report; Save a backup… is `POST /api/backup/save` with the blobs. The passphrase goes in `SZN_PASSPHRASE`
  (always set, empty for none, so `szn` never asks at a terminal) and the words on `szn`'s standard input, never on its
  command line. The app reads `identity` (or `key`), `root_key_file` and, for a new identity, `words` from the JSON; on
  failure it shows `szn`'s last line on stderr. It refuses a root key file that exists for a new or restored identity.
- The Android app (docs/ANDROID.md) runs the node in its own process and has no `szn` to call: its native library
  does the same steps. Add an identity and revoking a device sign with the root key on the phone, through
  `szn_daemon::rootkey`, which `szn identity join` and `szn device revoke` use too. The root key file comes from the
  system's document picker as an open file. The passphrase and the words stay in the app's memory. Only signed entries
  go to the API: the identity with `POST /api/identities`, its `device` entry and the `revoke` with `POST /api/entries`
  (a revoke keeps every entry of the device; past 6000 entry IDs the keep list goes in a blob, `POST /api/blobs`). The
  app refuses a root key of another identity than the one shown, and an identity the node has already.
- Pictures only through `/api/image`; the app decodes only JPEG and PNG (by their first bytes), refuses pictures over
  64 MB, over 12000 pixels on a side or over 400 MB decoded, and treats a 415 as no picture.

| Endpoint | Body or query | `szn` |
|---|---|---|
| `GET /api/status` | | `status` |
| `POST /api/shutdown` | `{}` | `stop` |
| `GET /api/peers`, `POST /api/peers/connect` | `{addr}` | `peers [connect <multiaddr>]` |
| `POST /api/sync` | `{}` | `sync` |
| `GET /api/library`, `POST /api/library/add`, `/remove`, `/scan` | `{path, shared, scan}`, `{path}`, `{path, quick}` (`quick`: User folders, above) | `library list\|status\|add\|remove\|scan` |
| `GET /api/import`, `POST /api/import` | `{path, set, drop}`, `{record, path, set, drop}` | `import <path>`, `import --list` |
| `GET /api/import/candidates` | | `import --candidates` |
| `GET /api/import/{id}`, `POST /api/import/{id}/edit`, `/sign`, `/discard` | `{set, drop, undrop}`; `/sign`: `{as}` | `import --review\|--sign\|--discard <id>`, `import --as` |
| `GET /api/import/{id}/tags`, `POST /api/import/{id}/tags` | `{files: [{path, tags: [{name, value}]}], all: {name, value}}` | (app) |
| `POST /api/whois` | `{path, member, lookup}` | `whois <file> [--member] [--no-lookup]` |
| `GET /api/search` | `?q=&limit=` | `search <text>` |
| `GET /api/show/{id}` | | `show <id>` |
| `GET /api/log/{entry}` | `?disc=` | `log <entry> [--disc]` |
| `GET /api/entries/{id}`, `POST /api/entries` | `{wire}` (an entry signed elsewhere) | `entry <id>`; `device add\|revoke` |
| `GET /api/blobs/{hash}`, `POST /api/blobs` | `{hex}` | `device revoke` (keep lists) |
| `POST /api/get` | `{target, tracks, record, to, zip, name, extras, skip, embed_cover, layout, apply_corrections, replace}` | `get` |
| `GET /api/downloads`, `POST /api/downloads/{id}/cancel` | `{}` | `downloads [cancel\|wait <id>]` |
| `GET /api/downloads/{id}`, `POST /api/downloads/{id}/pause`, `/resume`, `POST /api/downloads/clear` | `{}` | (desktop app) |
| `GET /api/uploads` | | (desktop app) |
| `GET /api/play/{pcm_id}`, `GET /api/play/{pcm_id}/state` | `?offset=&len=` | (desktop app) |
| `POST /api/preview`, `POST /api/preview/stop` | `{pcm_ids, record, replace}`, `{}` | (desktop app) |
| `POST /api/name` | `{template, target, tracks, record, zip}` | (desktop app) |
| `GET /api/follows`, `POST /api/follow`, `/unfollow`, `/follows/order` | `?as=`; `{key, limit}`, `{key}`, `{keys}` | `follow [--limit <size>]`, `unfollow`, `following [--order]` |
| `POST /api/limit` | `{key, limit}` | `limit <key> [<size>\|double\|default]` |
| `GET /api/profile`, `POST /api/profile` | `?as=`; `{name, about, avatar, as}` | `profile [set] [--as]` |
| `GET /api/link` | `?as=` | `link [--as]` |
| `POST /api/trust`, `/untrust`, `/block`, `/unblock` | `{key, text, as}` | `trust`, `untrust`, `block`, `unblock` |
| `POST /api/note` | `{target, kind, text, fields, other, as}` | `note` |
| `POST /api/retract` | `{entry, as}` | `retract` |
| `POST /api/mirror` | `{on}` | `mirror on\|off` |
| `GET /api/settings`, `POST /api/settings` | `{<key>: <value>, …}` | `download-dir [<folder>]` |
| `GET /api/network`, `POST /api/network` | `{kind, metered, data_saver, lan_permission, network, metered_downloads}` | (Android app) |
| `GET /api/devices`, `GET /api/devices/{key}/entries` | `?as=` | `device list`, `device entries` |
| `GET /api/identities`, `POST /api/identities` | `{key}` | `identity list`; `identity new\|join` |
| `GET /api/backup`, `GET /api/backup/file`, `POST /api/backup/save`, `/restore`, `/prefs` | `?blobs=`; `{path, blobs}`; `{sealed, settings, folders}`; `{platform, prefs}` (Backups, below) | `backup status\|save\|restore` |
| `GET /api/releases` | `?held=&by=&sort=&offset=&limit=` | |
| `GET /api/browse` | `?q=&kind=&show=&type=&format=&from=&to=&sort=&desc=&by=&artist=&class=&offset=&limit=&as=` | (app) |
| `GET /api/release/{id}`, `GET /api/artist` | `?record=&as=`; `?name=&offset=&limit=&as=` | (app) |
| `GET /api/key/{key}` | `?as=` | `limit <key>` |
| `GET /api/image/{hash}`, `GET /api/text/{hash}` | | (app) |
| `POST /api/files/fetch` | `{record, paths}` | (app) |
| `POST /api/lookup` | `{pcm_ids}` | (app) |
| `GET /api/groups`, `POST /api/groups`, `GET /api/groups/{id}`, `POST /api/groups/join`, `POST /api/groups/{id}/invite`, `/invites/{invite}/cancel`, `/remove`, `/leave`, `/folder`, `/sync` | §13 | `group …` |

Feed quotas (§6):
- `quota` is what a followed or trusted author uses of its quota: `{level, measure, used, of, entries, blob_bytes,
  busiest_day, limit, limit_entries, limit_per_day, default_limit, custom, shared, pool}`. `level` is `ok`, `near`
  or `over`; `measure` (`entries`, `blob_bytes` or `per_day`) is the one to show, with `used` and its limit `of`.
  `entries`, `blob_bytes` and `busiest_day` are the three uses; `limit` (bytes of small blobs), `limit_entries` and
  `limit_per_day` the quota in force; `default_limit` the class's default in bytes; `custom` whether the user set
  the limit. For a trusted key that shares a budget (§6), `pool` is `{by, keys, entries, blob_bytes, limit,
  limit_entries}`: the followed key it is charged to, how many keys share it, what they hold together and the
  budget; `shared` is true when `measure`, `used` and `of` are the budget's. `pool` is `null` for other authors.
  `quota` is `null` for the node's identities and for authors the node does not replicate.
- `GET /api/follows` gives `quota`, `entries` and `blob_bytes` with each followed and trusted key, and `reach:
  "relay_only"` with a followed key whose feed providers answer only through a relay (§8); `GET
  /api/key/{key}` gives `quota`. `GET /api/status` and `POST /api/sync` give `quota_warnings`: the authors `near`
  or `over`, each with its author fields and `quota`.
- `POST /api/limit` sets the limit of a followed or trusted author: `limit` is a number of bytes, a size text
  (digits with an optional fraction, then `B`, `K`, `M`, `G`, `T`, with or without a `B`, decimal; or `KiB`, `MiB`,
  `GiB`, `TiB`; any case), `"double"` (twice the limit in force) or `"default"`. It answers the author's fields with
  its `quota` and wakes the sync loop. A key that is neither followed nor trusted, one of the node's identities, or
  a limit of 0 is refused (400). `POST /api/follow` takes the same optional `limit`, checked before it follows.

`GET /api/settings` answers `{settings, defaults, restart, pending, download_dir, download_dir_shared}`: `settings`
has every key of the settings table with the value in use, `defaults` the value of each when it is not set
(`download_dir`: the default folder), `restart` the keys that take effect at the next start, and `pending` those of
them changed since the daemon started. Both also have `p2p_port`: the port of `p2p_listen` when it is the default
list on one port (`/ip4/0.0.0.0/tcp/P`, `/ip4/0.0.0.0/udp/P/quic-v1`, `/ip6/::/tcp/P`, `/ip6/::/udp/P/quic-v1`, in
any order), 0 when `p2p_listen` is empty (any port), `null` for any other list.

`POST /api/settings` changes one or several settings: `{<key>: <value>, …}` with the keys of the settings table and
`p2p_port` (0 to 65535; it sets `p2p_listen` to the default list on that port, or empty for 0). Each value is checked
(type, range, `upload_slots` at least 1, multiaddrs, the name template, the extras kinds); an unknown key, a bad value
or an empty body is refused (400, the message starts with the key) and nothing is written. `backup_dir: null`
removes the setting. The keys given are
written to the settings file the daemon was started with (made if missing; the file's other lines, comments
included, are kept as they are; a value of several lines is replaced whole; nothing is written unless the file then
reads back as the same settings with the new values). Settings not in `restart` are used at once: `download_dir`
(below), `download_dir_shared` (the download folder's sharing changes), `upload_slots` and `upload_rate` (pieces
already being served finish), `sync_interval_secs` and `metered_sync_interval_secs` (from the next round), `wifi_only`
(Network, below), `entry_cache_bytes`, `download_*` and `write_tag_fixes` (from the next download or signing), and
`backup_*` (Backups, below). It answers as `GET`.

Network (the Android app; docs/android/platform.md): the app reports the device's default network with `POST
/api/network`, each field optional: `kind` (`unknown`, `wifi`, `ethernet`, `cellular`, `vpn`, `other`, `none`),
`metered`, `data_saver` (Data Saver on for the app), `lan_permission` (the local network permission of Android 17; true
below), `network` (an opaque name of the network: a new name means the device moved, and every node of the daemon
drops its external addresses, reachability, relay reservations, TCP and relayed connections, restarts mDNS and UPnP,
dials the bootstrap list again and runs a Kademlia bootstrap; QUIC connections stay) and `metered_downloads` (the
user allowed downloads on metered networks, until the daemon stops). An unknown `kind` is refused (400). From the
report and the settings follow three switches, applied at once to the public node and the group nodes:
- `serving`: answer `Have`, `/szn/audio/1` and `/szn/blob/1` (else `busy`), announce, and listen through relays. Off
  with `kind` `none`, with Data Saver, and on a metered network while `wifi_only` is on; with the `phone` profile,
  also off until the first report.
- `downloads_held`: on a metered network while `wifi_only` is on, unless `metered_downloads`. A held download asks
  nothing of peers (requests in flight finish) and its `waiting` is `metered`.
- `lan`: mDNS and UPnP run (when their settings are on) and LAN addresses (private IPv4, link-local, IPv6
  unique-local, `.local` names) are dialled; off without `lan_permission` and on `cellular` or `none`.

`GET /api/network` (and `net.network` in `GET /api/status`) answers `{profile, wifi_only, reported, kind, metered,
data_saver, lan_permission, network, metered_downloads, serving, downloads_held, lan, sync_interval_secs,
network_changes}`: the report so far (`metered` `null` before one), the switches, the sync interval in use and how
many network moves were seen. A desktop node gets no report: everything stays on.

A new `download_dir` (an absolute path) is made if missing; it may not hold the data folder or be inside it
(`<data dir>/downloads` excepted). Downloads go there from then on, it becomes a library folder (shared by
`download_dir_shared`; a folder already in the library keeps its sharing, and `download_dir_shared` takes it), and the previous download folder stops being a library folder when it holds no files (it
stays on disk). The answer's `download_dir` and `download_dir_shared` (also at the top level, for `szn download-dir`)
are the folder in use. At start, a `download_dir` that cannot be made, or one set in the settings whose parent folder
is missing (a drive not plugged in), is offline and the node starts; the default folder is made with its parents.

For the desktop app:
- `GET /api/downloads` gives each job `size` (bytes of what is written: estimated from the record until the job is
  done, as the free-space check does per file: a file's blob size, a one-track file's `orig.size`, else 0.6 × its PCM
  bytes), `bytes_done` and `bytes_total` (bytes of `S` and blobs fetched and to fetch), `down_rate` and `up_rate`
  (bytes per second), `uploaded` (bytes of the job's tracks and blobs sent to peers since the daemon started), `peers`
  (how many sent pieces), `eta_secs`, `added_ms`, `what` (`release`, or `tracks` with `chosen`) and `waiting`.
  `bytes_done` counts the pieces verified (each once), blobs fetched whole, and tracks and blobs the node holds
  already; it is at most `bytes_total`, and equal to it once every piece has come (the job `rebuilding`, `done`, or
  `failed` in its rebuild). `waiting` says why a running job fetches nothing when no request has been out for 10 s:
  `no_peers` (no peer answered `Have`: none found or none reached; for a group's job, no member connected),
  `not_held` (the peers that answered hold none of what is missing; for a group's job, no member shares it with the
  group), `busy` (the peers holding it answer busy),
  `not_answering` (they time out, are dropped for timeouts, or went away) or `metered` (downloads are held on a
  metered network: Network, above; at once, not after 10 s); else `null`. The job goes on by itself when
  that changes: a download asks `Have` again every 5 s of each peer that lacks some of what is missing. Rates are
  bytes on the wire over the last 5 seconds: piece payloads (the FLAC streams of track pieces, blob bytes), not the
  bytes of `S` they decode to. `eta_secs` is the `S` and blob bytes left, scaled by the ratio of wire bytes to bytes
  verified so far, over `down_rate`; `null` before the first piece, while nothing arrives, and when the job is not
  running.
- `GET /api/downloads/{id}` adds `files: [{path, size, done, state}]` (the files the job writes, as planned from its
  options; `state` is `waiting` (nothing of it fetched yet), `arriving`, `held` (all fetched), `written` or `missing`
  (done jobs: written or not; failed and cancelled jobs: `missing`); `done` is its bytes fetched or written,
  estimated), `peers: [{peer, address, key, name, pieces, down_rate, up_rate}]` (the peers that sent pieces of it and
  those fetching its version from this node; `address` is the address of a connection, else one the node knows; `key`
  and `name` are `null`: a peer ID is not tied to a user key), and `pieces: {size, total, held, map}`: `map` has one
  character per piece of 1 MiB of what the job fetches, in the order fetched (tracks, then files): `H` held, `A`
  arriving (asked for; a paused job has none), `M` missing.
- `POST /api/downloads/{id}/pause` and `/resume` answer the job; pausing a paused job or resuming a running one does
  nothing; a job `rebuilding` or finished is refused. `POST /api/downloads/{id}/cancel` cancels a `running`,
  `paused`, `rebuilding` or `failed` job (§10, Downloads; a failed job's kept pieces are deleted) and answers
  `{cancelled: id}`; a job `done` or `cancelled` is refused. `POST /api/downloads/clear` drops the finished jobs,
  deleting the pieces failed ones kept, and answers `{cleared: n}`.
- `GET /api/uploads` gives `{uploads: [{id, version, release: {id, title, artist}, what, tracks, files, size, sent,
  up_rate, state, peers: [{peer, address, key, name, pieces, sent, up_rate, last_ms}], started_ms, last_ms}]}`: what
  peers fetch from this node, one row per version (`id` is the version, or `peer-<peer id>` for pieces asked without a
  version), newest first. `tracks` and `files` count the tracks and files the peers asked for that this node holds (by
  `Have`, else those they fetched pieces of); `what` is `release` when that is every track of the release; `size` is
  their size as `GET /api/downloads` estimates it (`null` without a record of the version); `sent` is the piece payload
  bytes sent; `state` is `uploading` while a piece went out in the last 5 seconds, else `idle`. A row goes 30 s after
  its last piece; a peer that fetches the version again after that starts a new row, counted from zero. The node forgets
  a peer's counts 10 minutes after its last piece or request, and keeps what `Have` requests named of at most 100,000
  tracks and files, all peers together, forgetting the oldest requests first (pieces of what they named then count as
  asked without a version).
- `GET /api/status` adds `down_rate` (all downloads and previews), `up_rate` (all uploads) and `jobs: {running,
  paused, done, failed, cancelled, uploading}` (`running` counts `rebuilding` jobs; `uploading` the rows of `GET
  /api/uploads` that are `uploading`); without a network the rates and `uploading` are 0. `download_name`,
  `download_extras` and `download_embed_cover` are the settings in use.
- `POST /api/name {template, target, tracks, record, zip}` answers `{example, folder, error}` for a name template on
  a release, as `get` would lay it out (`target`, `tracks` and `record` as `get` takes them): `example` is the path of
  the first track file below the output folder (with `zip`, the ZIP's name), `folder` the album folder; a template or
  layout the rebuild refuses gives `error` with `example` and `folder` `null` (status 200).

Playing:
- `GET /api/play/{pcm_id}?offset=&len=` (`pcm_id` the full track ID, here and in `/state`) sends bytes
  `[offset, offset + len)` (`offset` 0 and `len` 4 MiB when not given; `len` at most 4 MiB, larger is taken as
  4 MiB) of the track as a WAV file, `Content-Type: audio/wav`, status 200, with `Content-Range: bytes
  <first>-<last>/<size>` giving the file's size. The file is a RIFF header followed by `S` without its 16-byte header
  (little-endian, interleaved): 44 bytes of header (`WAVE_FORMAT_PCM`) for 16-bit audio, 68 bytes
  (`WAVE_FORMAT_EXTENSIBLE`: valid bits, channel mask 0x4 for mono, 0x3 for stereo, the PCM sub-format GUID) for
  24-bit audio; its size is the header + frames × frame size. Byte `o` past the header is byte `16 + o − header` of
  `S`.
- A track held in the library (any format; shared or not) is read at once, decoded piece by piece as serving does,
  and the range is sent whole. A track not held that a preview or a download fetches gives the bytes that have
  arrived from `offset` on (the piece holding `offset` and the following ones verified, so fewer than `len`, at least
  1); when none have arrived it waits up to 5 s and answers 204. The header is always there. An `offset` at or past
  the file's size is refused with 416, a track neither held nor fetched with 404, a track whose preview failed, or
  every download fetching it failed, with 502 when nothing from `offset` on has arrived.
- `GET /api/play/{pcm_id}/state` gives `{held, size, ready, seconds, state, error}`: `size` is the WAV file's size,
  `ready` the bytes from the start that can be read now (the header and the pieces verified from the first on;
  `size` for a held track), `seconds` the track's length; `state` is `held` (in the library), `arriving` (some pieces
  are here), `waiting` (fetched, nothing here yet), `failed` (with `error`) or `none` (`size` and `seconds` from a
  record holding the track, or `null`).
- `POST /api/preview {pcm_ids, record, replace}` fetches tracks to listen to before downloading them: one download
  marked as a preview, its tracks fetched in the order given, each from its start (a track's pieces wait for its
  outboard rather than fetch from a later track), from the connected peers and the providers of the version of
  `record` (default: the first record holding the first track). Tracks held in the library or already in a preview
  are skipped; `replace` removes the previews there first. A track no record holds is refused (400). It answers
  `{tracks: [state, with pcm_id]}` for every track given. A preview's pieces stay in the download store (`net/`, not
  `tmp/`); they are never written as files, and the version is not announced. A preview is removed (the download
  cancelled, its pieces deleted unless another download holds them) when none of its tracks was read (`/api/play` or
  its state) for 2 minutes (looked at every 10 s), when `replace` is given, on `POST /api/preview/stop {}` (answers
  `{stopped: n}`), and when the node starts. Previews are not jobs: `GET /api/downloads` does not list them.

`GET /api/identities` gives `{identities: [{key, fp, name, main, device, device_fp, state}]}`, the main identity
first; `state` is `active`, `waiting` (no `device` entry for this node's device key yet) or `revoked`. `POST
/api/identities` adds an identity with a new device key for it (or answers with the one it holds) and gives the same
fields with `new`; the daemon then syncs its feed. `GET /api/status` gives the main identity, its device key and
`identities`, how many the node holds.

Also:
- `GET /api/releases` lists releases one per version: versions with a visible record by an author who is not
  blocked, each with the record `get` rebuilds from (own, then followed in priority order, then trusted, then the
  rest; the newest; the lowest entry ID): `{releases: [{version, record, title, artist, kind, date, ts, author,
  records, tracks, held_tracks, thumb}], total, next}`. `title`, `artist` and `date` have the followed keys'
  corrections applied; `records` counts the version's visible records; `tracks` counts every track, HTOA included,
  and `held_tracks` those in a library folder; `thumb` is the thumbnail blob when the node holds it, else null.
  `held=true` keeps releases with a track in a library folder; `by` (a key or follow link) keeps records by that
  identity; `sort` is `name` (artist, then title; the default) or `new` (newest record of the version first);
  `limit` is 1 to 500 (60); `next` is the offset of the next page, or null.
- `GET /api/key/{key}` gives what the node knows of an identity: its author fields (`key`, `fp`, `class`, `name`,
  `priority`), `profile`, `about` and `avatar` when it has a profile, `link`, `local` (an identity of this node),
  `followed`, `you_trust` and `you_block` (by the identity acted as), its own active `trusts` and `blocks`, the
  followed keys in `trusted_by` and `blocked_by` (these four as user rows, see Library browsing), and `records`, how
  many records by it the node holds.
- `GET /api/image/{hash}` sends a blob the node holds (stored, or a file of a library folder, shared or not) when it
  is a JPEG or PNG by its first bytes, with that content type and `Cache-Control: private, max-age=31536000,
  immutable`; any other blob gets 415, SVG included, and one the node does not hold 404. `GET /api/text/{hash}`
  gives `{text, size, lossy}` for a blob of at most 2 MiB the node holds, decoded from its BOM, else as UTF-8, else
  as Shift_JIS when it decodes and has a double-byte character, else in the detected encoding; `lossy` says some
  bytes did not decode. `GET /api/blobs/{hash}` sends a JPEG or PNG with its type and anything else as
  `application/octet-stream` with `Content-Disposition: attachment`.
- `POST /api/files/fetch` fetches files of a record that the node does not hold from connected peers (the covers and
  scans, or the release paths in `paths`), waits up to 30 s, and answers `{files: [{path, blob, held}]}`.
- `POST /api/lookup` runs an orphan lookup (§8) of the tracks given by `pcm_id` and answers `{lookup, records}`:
  `lookup` as `whois` gives it, `records` the visible records holding any of the tracks, blocked authors left out,
  as `{entry, version, title, artist, author, thumb}`.
- `GET /api/follows` adds `own`: the identity acted as (`?as=`) with its active `trusts` and `blocks`; each
  followed, trusted and blocked author also has `avatar` (its profile picture's blob, or `null`) and `records` (its
  visible records), which the app's tables show. `GET /api/status` adds `download_name`, `download_extras`,
  `download_embed_cover` and `catalog` (a short text that changes whenever the library routes' answers may have
  changed, so the app reloads a page it shows; see Library browsing). Search hits add
  `kind`, `date` and `thumb`; `show` adds `held` to each file (the node holds the blob) and `thumb` to each record.

Imports and their review (§12):
- `POST /api/import` takes `{path}`, a release folder or a ZIP (a ZIP of a CD rip folder too), or `{record}`, one of
  the node's own release records: its folder or ZIP (`path` when given, else where the library holds most of its
  tracks) is imported again and filled from the record (its fields, its tags, the files it left out dropped), with
  `supersedes` naming it; `set` and `drop` apply after that. Signing it signs a record superseding the old one, as the
  old one's author unless `as` says otherwise.
- `GET /api/import/{id}` adds `edit` (an import of a record), `supersedes` (the entry it supersedes, or null) and
  `edited_tags` (the audio files whose tags differ from the files' as imported).
- `GET /api/import/{id}/tags` gives `{files: [{path, disc, n, format, tags: [{name, value}], pictures, writable, why,
  edited, image, tracks}], write_tag_fixes}`, one element per audio file in the tags snapshot's order: an image file
  once, with `image` true, `disc` and `n` null and every track cut from it in `tracks` (`[{disc, n}]`). `tags` are the
  file's comments that have a `=`, named as §12 maps them and decoded as the importer decodes tags; `pictures` its
  embedded pictures `{type, mime, width, height, blob}`; `writable` is false, with `why` saying why in a sentence, for
  a file tags cannot be written into; `edited` says its tags differ from the file's as imported; `write_tag_fixes` is
  the setting.
- `POST /api/import/{id}/tags` takes `files`, the whole tag list wanted for each file given, and `all`, one tag set
  on every audio file (alone where its name was, else last; an empty value takes the name out), applied after
  `files`. All of it applies or, on an error, none; it is held in the import until signing, and answers as `GET`. It
  is refused while the import runs, is being signed or is signed.
- `POST /api/import/{id}/sign` adds `rewritten` to its answer: the release paths of the files whose tags it wrote
  (none with `write_tag_fixes` off).

`szn init`, `szn identity words` and the root-key parts of `szn identity new|join` and `szn device add|revoke` run in
the CLI (the root key never reaches the daemon): it signs `device` and `revoke` entries and hands them over with
`POST /api/entries`, only for identities the node holds. `szn device add` shows the device key's fingerprint (in
groups of four characters, as `szn identity join` prints it) and asks before adding it at a terminal; `--yes` skips
the question. `szn import` reviews before signing (§12): it prints every file with its role and the findings, and
signs with `--yes`, at the prompt, or later with `--sign <id>`; it exits with 3 when signing is blocked. When the
import's `sharing` is not `null`, signing first shares `folder` with `--share` (`library add` with `shared`, which
adds and scans a folder that is not a library folder), signs without it with `--no-share`, asks `[y/N]` naming
`folder` (and `others` when there are any) when stdin and stdout are terminals and the output is not JSON (no by
default), and otherwise warns on stderr, naming `folder` and `--share`, and signs without sharing. Every command
takes `--json` to print the daemon's answers as they are. Without it, text printed to a terminal (standard output or
standard error, each on its own) has its control characters (C0, DEL, C1) and Unicode direction marks, embeddings,
overrides and isolates (U+061C, U+200E, U+200F, U+202A–U+202E, U+2066–U+2069) removed, since peers write most of
it; tabs and line breaks become spaces, except in text shown on several lines on purpose (a log, a note's text, a
profile's about), where they stay. Output to a pipe or a file is left as the daemon answered.

### Library browsing

The app's library pages use `GET /api/browse`, `GET /api/release/{id}` and `GET /api/artist`. They read a catalog the
daemon keeps in memory: the releases the library shows with their tracks, the artists their credits name, and the
users the node knows. The next request after a change builds it again: a change to the records, the trust sets, the
node's identities, the profiles, the library index or the stored blobs (a record's tags snapshot can arrive after
it), or tags read in the background. `catalog` in `GET /api/status` changes with each such change without building
it.

What the catalog holds:
- Releases: one per version with a visible record by an author who is not blocked, from the record `get` rebuilds
  from (as `GET /api/releases` picks it, without corrections); and one per library folder (or ZIP) with audio that no
  shown version covers. A version covers a folder when all its numbered tracks are in the folder, or all the
  folder's tracks are in the version.
- Local releases (those folders): `id` is `local-` and 32 hex characters (from the library folder and the path). Once a
  shown version covers the folder (it was signed), that id names the version's release in `GET /api/release/{id}`: one
  signed by the node's identities first, then the one holding most of the folder's tracks, then the first in version
  order. The title, artist, date, label and catalog number come from the files' tags (the most common value; the artist
  from `ALBUMARTIST`, else the one track artist, else "Various Artists" when the tracks name several), else from the
  folder's name ("Artist - Title", or the folder as the title and the folder above it as the artist). Tracks are the
  files in name order; a disc image's come from its cue sheet. `kind` is `cd` when the folder has a log or a cue sheet,
  or all tracks are 16/44.1 and no tag names a store; else `digital`. Tags are read once per file and kept by path, size
  and time. With more than 64 files to read, the catalog is built without them, they are read in the background, and
  answers carry `reading: true` until all are read.
- Release classes: `own` (a record by one of the node's identities), `local` (a folder no one signed), `shared`
  (a track of it in a shared library folder), `unshared` (tracks in library folders, none shared), `net` (no track
  in a library folder).
- Brought by trust alone: a release with no track in a library folder whose visible records' authors (blocked ones
  left out) include a trusted key that is not followed (§6) and no followed key (the node's identities included). A
  version that a followed key and a trusted one both signed is not, nor is one with a track here (a folder it
  covers, a download); authors of the class `other` count for nothing either way. Such releases are all `net`.
- Artists: each release's artist and each track's artist (the release's when the track has none), split into names.
  - Listed credits: a file may list a credit's artists one per value, as MusicBrainz Picard writes them: `ARTISTS`
    for its `ARTIST`, `ALBUMARTISTS` for its `ALBUMARTIST` (ID3v2 `TXXX`, APEv2 and MP4 freeform tags of these
    names map to them, §12). The files read are those of the tags snapshots of the records shown, when held, and
    those of local releases. A credit with such a list splits into the list's names, as the list spells them,
    wherever the library credits it (§11 form); when several lists are found for one credit, the first is used
    (records by version, then local folders).
  - A list is used only when it matches its credit (a list left over from tags edited since is not): in §11 forms,
    the values are found in the credit in their order without overlapping; before the first and after the last
    there is nothing but spaces and punctuation; between two there is at least one character and at most 64
    bytes, made of spaces, punctuation and the join words `feat`, `ft`, `featuring`, `vs`, `versus`, `and`, `x`,
    `with`, `w`, `cv`, `pres`, `presents`, `meets`, `meet`, `und`, `et`, `y`, `e`, `con`, `avec`, `mit`,
    `starring`, or of one other word alone (between spaces, or in characters from U+3000 on, as "と"). A list of
    one value holding `/` is also tried as values joined by `/` (how Picard writes several values in ID3v2.3).
    Lists of more than 64 values and credits of more than 2,048 bytes are not read.
  - Other credits split by rules. "feat.", "ft.", "featuring", "vs." and a bracketed "(feat. …)" always split.
    "&", ",", "and", "x", "×", "/", "+", "、", ";" and "with" split only when a part is a name the library credits
    alone somewhere and no two unknown parts are side by side: "Simon & Garfunkel" and "Earth, Wind & Fire" stay
    one name; "Kōzō Arai & Anaïs Ferrand" is two when "Anaïs Ferrand" is credited alone. The names of lists count
    as credited alone, and one of them stays whole in any credit; the pieces of a listed credit do not count.
  - "Various Artists", "VA", "Unknown Artist" and the like name no one. Two names are one artist when their §11
    forms are equal; the most common spelling is shown. An artist's `releases` are those whose artist names it,
    `appears` those where only tracks do.
- Users: the node's identities (class `own`), followed keys (`followed`, with `priority`), trusted (`trusted`) and
  blocked (`blocked`) keys, and the other authors of visible records and members of the node's private groups (§13)
  (`other`).

Rows:
- Release row: `{id, version, record, title, artist, credits, kind, date, year, label, catalog, bits, rate, format,
  discs, tracks, held_tracks, seconds, size, class, thumb, signer, records, path, added_ms}`. `id` is the version
  (hex) or `local-…`. `credits` are the names of the artists `artist` credits, in order, as `GET /api/artist` takes
  them. `bits`, `rate` and `format` (`"24/96"`) are the most common format of the tracks. `size` adds up the
  original audio files and the other files (a track without its original file counts as PCM). `signer` is the
  shown record's author as a user row (null for a local release); `records` counts the version's visible records;
  `path` is the library folder holding most of its tracks, or null; `added_ms` is the newest record's `ts` (local:
  the newest file's time); `thumb` is the thumbnail blob when held (local: the folder's cover image, when its hash
  is known).
- Track row: `{pcm_id, disc, n, title, artist, credits, seconds, size, held, class, thumb, release: {id, title,
  artist, year}}`. `artist` is the release's when the track has none; `credits` as in a release row; `held` means it
  is in a library folder; `class` and `thumb` are the release's.
- User row: `{key, fp, name, avatar, class, priority, records}`. `avatar` when held; `records` counts its visible
  records.
- Artist row: `{name, releases, appears, tracks, seconds, year, covers}`: counts, the length of its tracks, the year
  of its newest release, up to four thumbnails of its releases.

`GET /api/browse` searches and lists:
- `q`: an item matches when every word of the §11 form of `q` is in its text (releases: title, artist, their
  romanised forms, label, catalog number, event, year; tracks: title, artist, release title; artists: name; users:
  name, fingerprint, key).
  The score is 100 when the name (a title, an artist's or user's name; a user without a name: the fingerprint)
  equals `q`, 70 when it starts with it, 50 when it holds it, 35 when one of its words starts with the first word
  of `q`, else 20. A release takes the higher of its title's score and 0.6 of its artist's.
- Filters: `kind` is `all` (default), `releases`, `tracks`, `users` or `artists`. `show` lists the release classes
  kept (all five when it lists none), `trusted` to keep the releases brought by trust alone, and `blocked` to also
  list blocked users; without `show`, all five classes and `trusted`. `type` keeps release kinds, `format` formats
  (`bits/kHz`), `from` and `to` years (inclusive; releases without a date are left out). `by` keeps releases with a
  visible record by that key. `artist` keeps the releases whose artist or tracks name that artist, and the tracks
  that credit it; with `kind=artists`, only that artist. Tracks follow their release's filters; an artist is listed
  when one of its releases passes. `class` picks the user classes (`own`, `followed`, `trusted`, `blocked`, `other`,
  and `member` for the members of the node's private groups (§13) of any class but `blocked`; default `own`,
  `followed` and `member`, `trusted` when `show` keeps it, and `blocked` when `show` has it).
- Order: `sort` is `relevance` (default), `title`, `artist`, `date`, `release` or `length`; `desc` (`true` or `1`)
  reverses it. Relevance is by score, ties in the default order; without `q` it is the default order: releases by
  artist then title, tracks by artist then the release's date, disc and number, artists and users by name. `title`
  sorts tracks then by artist and releases by artist; `artist` sorts releases then by title; `date` puts the oldest
  release or track first, and the artist with the newest release first; `release` sorts releases as `title` and
  tracks by release title, disc and number. Releases and tracks without a date come last either way. Users are
  always by name.
- Pages: `offset` and `limit` (1 to 500, default 60) apply to each list. `kind=all` answers `{best, releases,
  tracks, users, artists, formats, reading}`, each list `{items, total}`. `best` (only with `q`) is up to six rows
  with `kind` (`release`, `artist`, `user` or `track`): the highest scores, with 3 added for artists, 2 for releases
  and 1 for users, of at least 35. Other kinds answer `{items, total, next, formats, reading}`; `next` is the offset
  of the next page, or null. `formats` lists the formats of the releases that the filters other than `format` keep,
  whatever `q`, by bits then rate.

`GET /api/release/{id}`: `id` is a release's `id`, or a version, release record or track ID as `show` takes them;
`?record=` shows another visible record of the version. The answer is the release row with the shown record's
title, artist, kind, date, label, catalog number, signer and thumbnail, plus:
- `credits` (the artist's names, in order), `event`, `signed_ms` (the record's `ts`), `folder` (`{path, shared}` or
  null), `reach` (`{public}`: whether a library folder holding a track of it here is shared, not only the one in
  `folder`);
- `store`: `{store, url, as_downloaded}` for a digital record; for a local release the store a tag names, with
  `url` and `as_downloaded` null; else null;
- `log`: `{score, accuraterip}`, the log score and AccurateRip match the node checked for the record (else for the
  version, from the node's own audio), or null (always for a release that is not a CD);
- `discs`: `[{n, title, tracks: [track row]}]` (`title` null);
- `files`: `[{path, role, size, blob, held}]`, the original audio files (`role` `audio`; `held` when all their
  tracks are) and the record's other files, in name order;
- `versions`: the album group's versions in ranking order, `[{record, version, title, artist, kind, date, signer,
  class, current, signed_ms, log}]` (`signed_ms` and `log` of the record listed, as for the page);
- `also_on`: release rows of the other releases holding one of its numbered tracks; `more_by`: up to 60 other
  releases of its first credited artist, newest first;
- `notes`: as `show` gives them for every record of the group, each with `retractable` (its author is an identity
  this node signs for);
- `corrections`: `[{field, track, current, suggested, by}]`, the followed keys' `metadata` corrections that `get`
  would apply and that differ from the record; `track` is null for album fields, else `{pcm_id, disc, n}`; `by` is
  a user row;
- `job`: the newest running or rebuilding download of the version or record, as `GET /api/downloads` gives it;
  null when there is none or the network is not running;
- `can_edit` (the record's author is an identity this node signs for) and `can_sign` (a local release).

For a local release `versions`, `notes` and `corrections` are empty and `log`, `signed_ms` and `job` null.

`GET /api/artist?name=` (any spelling with the same §11 form): the artist row with `releases` and `appears` as
release rows, newest first, and `tracks` as `{items, total, next}`: its tracks by their release's date (newest
first), then disc and number, paged by `offset` and `limit` (1 to 500, default 100). A name the library does not
credit is refused (400).

### Backups

A backup file holds what a restore from the recovery words or the root key file alone does not bring back: what the
node keeps for itself, and its own entries when no other node is online to send them. It holds no private key (root,
device or peer key), not the API token, no audio or library file, no cache, no other author's feed (group entries
and the members' `device` and `revoke` entries aside) and no download piece. It is private: it holds the founder's
group invites.

The file:
- The line `sazanami backup v1`, then the main identity's `szn1…` key, each ended by a line feed, then an age v1 file
  (age-encryption.org/v1, binary) with one `X25519` recipient stanza. The recipient is the identity's ed25519 public
  key in Montgomery form (RFC 7748's map, `u = (1 + y) / (1 − y)`); its secret is the first 32 bytes of SHA-512 of
  the root key's seed (X25519 clamps them). These are the keys age's `ssh-ed25519` recipients use, here in a plain
  `X25519` stanza: with that secret written as age writes X25519 identities (`AGE-SECRET-KEY-1…`) in `key.txt`,
  `tail -n +3 <backup> | age -d -i key.txt` opens a backup (checked with age 1.2.1). The node encrypts with the
  identity's public key, which it has; opening a backup takes the root key (its words or its file). There is no
  password.
- The age plaintext is the CBOR map (§5, Encoding) `{payload, signer, sig}`: `payload` one zstd frame (RFC 8878)
  holding the backup map in the same CBOR; `signer` the device key (32 bytes) of the install that made it for the
  main identity; `sig` (64 bytes) that key's ed25519 signature over `"SZB1" ‖ payload`.
- Opening checks, in this order, and nothing is written unless all of it passes: the first line (any other file is
  not a backup; a larger version number is refused as made by a newer Sazanami, saying to update it); the second
  line against the root key given (a backup of another identity is refused, naming that identity's fingerprint and
  key); the age file (a damaged or cut file is refused); the signature; the payload, decompressed (at most 1 GiB) and
  read; its `identity`, the same as the second line's; and the signer: a `device` entry for it signed by the root key
  among the backup's `entries`, and no `revoke` of it there.
- File names the node chooses: `sazanami-backup-YYYY-MM-DD-HHMMSS.szbackup` (UTC). Every copy is written as a private
  file (Data folder and settings, above) under a temporary name in the same folder, then renamed.

The backup map (fields this version does not know are ignored, at every level; a missing list or map is empty):

| Key | Value |
|---|---|
| `v` | 1, the format version; a larger one is refused as above |
| `made`, `app`, `platform` | when it was made (Unix ms); the version of the program; `linux`, `macos`, `windows` or `android` |
| `identity` | the main identity (32 bytes) |
| `devices` | `[{identity, device}]`: the install's device key for each identity it held |
| `identities` | `[{key, state}]`: the node's other identities in the order added, `state` as `GET /api/identities` gives it |
| `follows` | the main identity's follows (32-byte keys) in priority order (§6) |
| `limits` | `[{key, bytes}]`: the author limits the user set (§6) |
| `groups` | `[{id, name, founder, identity, state, joined, folder, invite, error, invites}]`: the private groups as the store keeps them (§13), `folder`, `invite` (the invite's CBOR while joining) and `error` only when set; `invites`, on the founder's node, `[{invite, created, name, used, used_by, cancelled}]` with `invite` the invite map's CBOR (§13, Invite links) and the last four only when set |
| `folders` | `[{path, shared, groups}]`: the library folders but the download folder, with the IDs of the groups each is shared with |
| `settings` | the keys set in the settings file that this version knows, with their values (text, integers, booleans, lists) |
| `prefs` | `{<platform>: {…}}`: the apps' own preferences (`POST /api/backup/prefs`) |
| `entries` | `[[entry_bytes, sig]]`: every entry the node holds with its bytes (valid, pending, or signed by a revoked device) that one of its identities authored, in any scope, or that belongs to one of its groups, with the public `device` and `revoke` entries of the authors of those group entries; `device` and `revoke` entries first, then by `ts` and ID |
| `blobs` | the small blobs those entries name that the node holds (`refs::small_blobs`: logs, cues, playlists, tag snapshots and thumbnails up to 1 MiB, avatars, keep lists) |
| `blobs_left_out` | true when the backup was made without the small blobs: `blobs` then holds only keep lists |

Restoring puts a backup of the node's main identity back, adding and removing nothing else:
- The other identities come back as `identity join` adds them: a new device key each, shown with its fingerprint,
  which waits for its root key holder (`szn device add`).
- Follows the node does not have are appended in the backup's order (its own identities are skipped); a limit is
  set where the user has set none.
- Groups the node is not in are added as the backup has them, without their folder. The entries go in through the
  store's checks, as from the network: a group's through that group's store, the rest as from a feed sync (an entry
  refused or invalid is counted and left out); an entry of one of the node's identities that is held is marked kept, as
  one it signs is. A small blob goes in with an entry held now whose device is known, as
  with a sync answer. Each group added and `joined` or `joining` gets its folder back when the backup's path exists
  here, else a new one (§13, Sharing folders with groups); the node signs a `peer` entry for its new group node when
  it can sign as the group identity, and starts it.
- The founder's invites come back with when they were used or cancelled; a token the node has is left as it is. An
  invite names the founder's group node (`peer`, `addrs`), whose peer key is not in the backup: one made before a
  restore on a new install reaches nobody, and the founder makes a new one.
- Settings (when asked): each key the backup sets, one at a time through `POST /api/settings`'s checks, except
  `api_listen`, `api_host_names`, `p2p_listen`, `p2p_external`, `net_profile`, `download_dir`, `backup_dir`, `ffmpeg`
  and `ffprobe` from a backup made on another system, and a path that does not exist here. Each one left is listed
  with why.
- Folders (when asked): a folder whose path exists is added (or its sharing set) with its sharing and the groups of
  the node it was shared with, and scanned; a missing one is listed. The Android app has the user pick each again
  (docs/ANDROID.md).
- The apps' preferences: those of a platform the node keeps none for are kept for its next backups (a platform's
  own app sends its own); the report gives the backup's as `prefs`, and an app applies its own when asked.
- Revoking the old install (when asked, and only with the root key in hand): the restoring client signs a `revoke`
  of each device key the backup lists for the main identity, other than this node's, keeping every entry that key
  signed that the node holds but its `peer` entries (in a keep-list blob past 6000). A device key revoked already is
  left. Other identities' old device keys need their own root key (`szn device revoke`).

`szn init --recover --backup <file>` (or `--root-key <file> --backup <file>`) opens the backup before writing
anything, sets the node up, then restores it with its settings and folders (`--revoke-old` also revokes). `szn
backup restore <file>` restores into the running daemon: the words are asked as `szn init --recover` asks them (or
read from standard input), or `--root-key <file>`; `--settings` and `--folders` (off by default) put those back too;
`--revoke-old` revokes. `szn backup save <file> [--no-blobs]` writes a backup of the running node (refusing to
overwrite a file that is not a backup); `szn backup status` shows the automatic copies.

Automatic copies: while `backup_auto` is on, the daemon writes a backup into `backup_dir` when it has made none there
yet, every 24 hours, and 60 s after a change that matters settles: follows and their order, limits, the identities,
groups (joined, left, their state), invites (made, used, cancelled), library folders and their sharing, the
settings file and the apps' preferences (a digest of these is compared every 15 s). It keeps the last `backup_keep`
of the copies it made in that folder (kept in its `meta`) and deletes no other file there. A copy that fails is
tried again a minute later; the status says why. In the Android app the daemon also keeps one copy for Android's own
backup (docs/ANDROID.md), on the same schedule, without the small blobs when the full one is over 25,000,000 bytes
(Android's limit for an app is 25 MB). For tests, `SZN_TEST_BACKUP_SECS=<n>` in the daemon's environment makes a
copy every n seconds and a second after a change settles.

Local API:
- `GET /api/backup`: `{auto, dir, keep, last, error, copies, system}`: the three settings, the last copy
  `{time, path, size, blobs_left_out}` (null when none), why the last attempt failed or, with `backup_auto` on and no
  `backup_dir` (a settings file edited by hand), that the folder is missing (else null), the paths of the copies
  the daemon keeps, and in the Android app `system: {path, last, error, max}` (null elsewhere).
- `GET /api/backup/file?blobs=` (default true): the backup of the node now, as `application/octet-stream`, its name
  in `Content-Disposition`. `POST /api/backup/save {path, blobs}` writes it to `path` (absolute) and answers `{path,
  size, made, blobs_left_out}`. Both refuse (400) when the node's device key for its main identity is revoked.
- `POST /api/backup/restore {sealed, settings, folders}`: `sealed` is the age plaintext in hex (the client opened the
  file with the root key; the daemon never sees the root key), checked whole as above (the identity must be the
  node's main one); `settings` and `folders` default to false. It answers what it did: `{identity, fp, made, app,
  platform, follows: {added, in_backup}, limits: {set, in_backup}, groups: [{id, name, role, state, added, folder,
  invites}], invites, entries: {in_backup, stored, known, invalid, refused, skipped}, blobs: {in_backup, stored,
  left_out}, identities: [{key, fp, device, device_fp, state, added}], settings: {applied, skipped: [{key, value,
  why}], restart} or null, folders: [{path, shared, groups, state}], devices: [{identity, device, device_fp}],
  prefs}`; a folder's `state` is `added`, `kept`, `missing`, `failed` or `not_restored`. The client adds `revoked:
  [{device, device_fp, entry, kept, outcome}]` when it revoked (`entry` the revocation's ID, null when the key was
  revoked already). The body may be up to 1 GiB.
- `POST /api/backup/prefs {platform, prefs}`: the app's preferences (a JSON object of text, whole numbers, booleans,
  lists and objects) kept for the next backups under `platform` (lower-case letters).

## 11. Search normalisation

The same function normalises indexed text and queries:
1. NFKC.
2. Unicode default case folding.
3. Hiragana U+3041–U+3096 → katakana (+0x60).
4. U+301C, U+FF5E, U+2053 and `~` → `~`.
5. U+30FC, U+2015, U+2014, U+2010 → U+30FC; U+2212 → `-`. (Decoders map CP932 0x815C to U+2015 or U+2014 and
   0x817C to U+FF0D, which step 1 turns into `-`, or U+2212.) `-` itself is not folded to U+30FC.
6. Runs of whitespace (Unicode `White_Space`, as Rust's `char::is_whitespace`) → one space; trim.

Indexed fields: title, artist, the Latin fields, catalog, event, label, folder, and track titles and artists. Queries
of 3 or more characters after normalisation use FTS5 trigram `MATCH`. Shorter queries use `LIKE` on the normalised
column, because trigram `MATCH` returns nothing for them. The library index keeps raw ZIP name bytes, so names can
be decoded again.

## 12. Import

- Each audio file is decoded once to compute `pcm_id`, its length and the CD values. The file's own checksum is
  checked when it has one:
  - the FLAC STREAMINFO MD5 (when not zero) against MD5 of `S` without header;
  - the WavPack, TAK and APE embedded MD5.

  A mismatch blocks signing.
- Before ffmpeg is used, the container header is parsed:
  - WavPack files with the hybrid, DSD or float flags are rejected (ffmpeg would decode only the lossy part of a
    hybrid file);
  - float TAK, APE or TTA files are rejected.

  The decoded frame count must equal the container's.
- `folder` comes from the folder or ZIP name. A name of the form `[YYYY.MM.DD] [Circle] [CATALOG] Title` is parsed
  into `date`, `catalog`, and `artist_latin` and `title_latin` (when they differ from the tags), editable before
  signing.
- For releases other than `cd`, tracks are numbered 1..N in file order when track numbers are missing or repeated. The
  original numbers stay in the tags snapshot.
- In a CD track rip of a disc with a track 0 (by the log's TOC), the file of track 0 is: in the cue, the first `FILE`,
  holding only track 1's `INDEX 00` at `00:00:00` (track 1's `INDEX 01` starts the next `FILE`); without a usable
  cue, the first file in name order when it is the only one the log's file names or the `TRACKNUMBER` tags leave
  without a number, or, numbering by file order, when there is one file more than the TOC has audio tracks. Its CRCs
  are bound to the log when the log gives any; it has no AccurateRip values (§3). A `FILE` holding only a later
  track's `INDEX 00` (a pre-gap ripped as a file of its own) is not a track and blocks signing.
- **Import review**, before signing:
  - shows every file of the release with its role;
  - shows the log and the tags snapshot, with what is likely personal highlighted: user names (the folder after `Users`,
    `Documents and Settings` or `home` in a path, except the generic `Public`, `Default`, `Default User`, `All Users`,
    `Administrator`, `Admin`, `User`, `Owner`, `Guest` and `Shared`, case aside) and e-mail addresses (in URLs too).
    Plain paths (`Z:\Music\…`) and URLs are not highlighted: logs nearly always hold paths, and store files the store's
    URLs;
  - lets the user drop files, edit fields and edit the tags of the audio files (Tag fixes, below). The log bytes
    and the audio are never changed.
- **Tag fixes** go into the record first; writing them into the files is a second step behind the setting
  `write_tag_fixes` (§10, on by default).
  - The record: the tags snapshot takes the new values of every name whose values changed (case aside). All values
    of such a name are replaced together, at the place of its first comment, spelled as the user spelled it; a new
    name goes last; every other comment keeps its bytes, comments without `=` included. New values are UTF-8. A name
    is 1 or more printable ASCII characters (0x20 to 0x7D) without `=`; a value holds no NUL; a file's comments stay
    under 8 MiB. The record's other fields follow: a release `title`, `artist`, `date` or `catalog` that was what
    the first track's tags gave (`ALBUM`; `ALBUMARTIST`, else `ARTIST`; `DATE`; `CATALOGNUMBER`) takes what the new
    tags give; a track file's `title` and `artist` take its new `TITLE` and `ARTIST` (tracks cut from an image keep
    none, as at import); the personal-data findings of the edited files are made again. A store download
    (`digital`) whose tags were edited is signed with `as_downloaded` false, whether or not the files are rewritten.
    Downloads rebuild files with the snapshot's tags (§10), so they get the fixes in every case.
  - The files, with `write_tag_fixes` on: signing first writes the fixes into the files. Only the changed names are
    written: the pictures, the other tags, the FLAC vendor string and cue sheet, and the audio bytes stay as they
    were. Each file is written to a hidden temporary file beside it (`.<name>.<random>.szn-tmp`, which library scans
    skip; `<name>` is cut at a character boundary to keep the whole name within 255 bytes),
    read back (its tags must read as the ones asked for and its pictures as the old ones) and decoded: every
    track cut from it must keep its `pcm_id`, and its own checksum must still match. Only when every file passes are
    the copies renamed over the originals (on Android by the swap of §10, Rebuilding the release); otherwise the
    copies are deleted and nothing is signed. A file whose tags changed on disk since the import is refused (import
    it again); one that already carries the fixes (an earlier signing that failed after writing) is only checked.
    The record's `orig` of a rewritten file is the new file's. With the setting off the files are never touched.
  - A ZIP release is rewritten the same way: a new ZIP beside it, the fixed members written anew and every other
    member copied as it is (compressed bytes, name, time, comment), checked, then renamed over the old ZIP. The record
    describes the new ZIP.
  - A disc image with a cue is one audio file: its tags (album-level, as the image's own tags are) are edited and
    written into the image file; the cue sheet stays as ripped, as the log does. Per-track titles of an image come
    from the cue and are not edited here.
  - Where tags go, by format: FLAC, the VORBIS_COMMENT block (one is added when there is none; an ID3v2 tag before
    `fLaC` is kept). WavPack, APE, TAK and TTA, the APEv2 tag at the end of the file, before an ID3v1 tag (kept; an
    APEv2 tag is added when there is none); existing items keep their key's spelling and their flags, new names are
    written as `Title`, `Artist`, `Album`, `Album Artist`, `Year`, `Track`, `Disc`, `Genre`, `Comment`, `Composer`,
    others as spelled. WAV, the RIFF INFO list for a single value of a name it holds (or of an INFO name when the file
    has INFO and no ID3v2 tag), the ID3v2 tag otherwise (made when missing). AIFF, the text chunks for `TITLE`,
    `ARTIST`, `COPYRIGHT` and `COMMENT` when the file has them there, the ID3v2 tag otherwise. MP4, the `ilst` atoms
    of the table below; `TRACKNUMBER` with `TRACKTOTAL` and `DISCNUMBER` with `DISCTOTAL` share `trkn` and `disk`,
    numbers up to 65535. An ID3v2 tag that is rewritten is written as ID3v2.4, UTF-8, every frame stored plain (no
    compression, unsynchronisation or data length indicator); a `WXXX` frame whose description is in UTF-16 is
    written in UTF-8.
  - Files tags are not written into, the review saying why: a FLAC file with more than one VORBIS_COMMENT block; a
    WavPack, APE, TAK or TTA file with an ID3v2 tag at its start or an APEv1 tag; a WAV file that is not RIFF (RF64,
    Wave64) or an AIFF file that is not AIFF or AIFF-C; a WAV or AIFF file over 4 GiB, whose chunk sizes do not
    match its length, or without exactly one audio chunk (`data` in WAV, `SSND` in AIFF); a WAV or AIFF file whose
    ID3v2 tag would lose frames when rewritten. Such a file stays as it is; the record takes the fixes. For a
    compressed WAV or AIFF member of a ZIP, the review checks its header only, and the rest on writing.
  - An ID3v2 tag loses nothing when every frame outside the names edited is in the new tag with the same ID (ID3v2.3
    IDs upgraded), group, encryption method and data, setting aside text encodings, a terminating NUL,
    unsynchronisation, compression, the data length indicator, the status flags, the extended header and padding;
    a `POPM` play counter counts by its value; ID3v2.3's `TYER`, `TDAT` and `TIME` count as kept in one `TDRC`
    holding the same date. An ID3v2.2 tag, or one that cannot be read or written through, counts as losing frames.
    Tags known to lose frames: one with an encrypted frame; one with a frame ID3v2 allows once per key given twice
    (two `TIT2`, two `TXXX` of one description), of which one is dropped; an ID3v2.3 tag with a frame both grouped and
    compressed. The review checks a WAV or AIFF file's ID3v2 tags by writing them anew on their own; writing checks
    the rewritten copy against the file. A file found to lose frames only on writing is left as it is (its copy
    deleted) and marked not writable in the review; signing goes on, and `rewritten` leaves it out.
- Non-FLAC tags map to Vorbis comment names, in source order:

| Source | Mapping |
|---|---|
| APEv2 (TAK, APE, WavPack, TTA) | key upper-cased; `YEAR`→`DATE`, `TRACK`→`TRACKNUMBER`, `DISC`→`DISCNUMBER`, `ALBUM ARTIST`→`ALBUMARTIST`; binary cover items → pictures |
| ID3v2 (AIFF, WAV, TTA) | `TIT2` TITLE, `TPE1` ARTIST, `TALB` ALBUM, `TPE2` ALBUMARTIST, `TRCK` TRACKNUMBER, `TPOS` DISCNUMBER, `TDRC`/`TYER` DATE, `TCON` GENRE, `TCOM` COMPOSER, `COMM` COMMENT, `TXXX:<desc>` desc upper-cased; `APIC` → pictures |
| MP4 (ALAC) | `©nam` TITLE, `©ART` ARTIST, `©alb` ALBUM, `aART` ALBUMARTIST, `trkn` TRACKNUMBER and TRACKTOTAL, `disk` DISCNUMBER and DISCTOTAL, `©day` DATE, `©gen` GENRE, `©wrt` COMPOSER, `©cmt` COMMENT, `----:com.apple.iTunes:<name>` name upper-cased; `covr` → pictures (type 3) |
| AIFF text chunks (AIFF) | `NAME` TITLE, `AUTH` ARTIST, `(c) ` COPYRIGHT, `ANNO` COMMENT (one per chunk), before the ID3v2 tag |
| RIFF INFO (WAV) | `INAM` TITLE, `IART` ARTIST, `IPRD` ALBUM, `ICRD` DATE, `IGNR` GENRE, `ICMT` COMMENT, `ITRK` TRACKNUMBER |

Other keys keep their name upper-cased. Values are written as UTF-8. A field of several values (NUL-separated in
ID3v2.4 and APEv2, several data atoms in MP4) gives one comment per value: MusicBrainz Picard's `TXXX:ARTISTS`,
APEv2 `Artists` and `----:com.apple.iTunes:ARTISTS` give one `ARTISTS` comment per artist (likewise
`ALBUMARTISTS`). RIFF INFO items and AIFF text chunks that are not UTF-8 are not read; a tag fix that does not
edit their name keeps their bytes.

## 13. Private groups

A private group is a set of identities that share records and audio among themselves only. One identity founds it and
is its only inviter. The founder's identity signs a certificate (a `member` entry) for each member's identity key;
group nodes talk only to peers whose identity holds a valid, unrevoked certificate. There is no shared group secret.
Why, and how groups sit beside the public network: [DESIGN.md](DESIGN.md), Privacy and private groups.

### Group entries

A group is named by its **charter**, an entry of type `group` by the founder. The group's ID is the charter's
`entry_id`. Every other entry that belongs to a group carries the group's ID in a top-level field of the entry map:

```
entry = { "v": 1, "author": …, "signer": …, "ts": …, "type": tstr, "body": map,
          "group"?: bstr(32) }           ; the group's ID; absent: a public entry
```

The field is inside the signed bytes, so an entry signed for a group cannot be shown as a public one, nor as one of
another group. In key order it sorts between `type` and `author` (§5, Encoding).

New types (signed by a device key, like every type but `device` and `revoke`):

**`group`** (the charter) `{ "name": tstr, "nonce": bstr(16) }`
No `group` field: its own ID is the group's. `name` is 1 to 100 bytes of text without control characters. `nonce` is
random, so that two groups with one name by one founder differ. The author is the group's **founder**.

**`member`** (a certificate) `{ "key": bstr(32), "name"?: tstr }`, with `group`
The founder admits the identity `key`. `name` is the name the founder gave the invite (at most 100 bytes).

**`unmember`** (a revocation) `{ "key": bstr(32) }`, with `group`
The founder removes the identity `key`.

**`peer`** (a member's group node) `{ "peer": bstr, "addrs"?: [bstr], "name"?: tstr }`, with `group`
`peer` is the libp2p peer ID (its bytes) of the group node that the signer runs for this group; `addrs` up to 16
multiaddrs (their bytes) it listens on; `name` the name the member shows in the group (at most 100 bytes; the node
puts the identity's profile name there when it has one).

`release`, `note` and `retract` may carry `group`. `device`, `revoke`, `profile`, `trust`, `untrust`, `block` and
`unblock` never do.

Validity, on top of §5:
1. An entry of type `group`, `member`, `unmember` or `peer`, or with a `group` field, is a **group entry**. A store
   takes a group entry only through the node of that group (Group nodes, below), and only for a group the node is in.
   A public node refuses one as it refuses an entry that fails the encoding check (not stored, not recorded as
   invalid, the peer dropped for the session); a group's node refuses public entries (but `device` and `revoke`,
   which it needs to check signatures) and entries of other groups the same way.
2. `group` carries no `group` field; `member`, `unmember` and `peer` carry one. A `device`, `revoke`, `profile`,
   `trust`, `untrust`, `block` or `unblock` entry with a `group` field is invalid.
3. A `member` or `unmember` entry whose `key` is its own author is invalid. The others count only when their author
   is the founder (the charter's author).
4. Membership is a register per (group, `key`): the active entry (§5, Clocks) among the founder's `member` and
   `unmember` entries for that key. The identity is a **member** while the active one is a `member` entry. The founder
   is always a member and needs no certificate. A removed identity can be invited again (a new `member` entry with a
   higher `ts`).
5. `peer` is a register per (group, signer): the active entry wins. It counts while its author is a member.
6. Other group entries count (are shown, synced and served) while their author is a member. Entries of a removed
   member stay stored, and count again if the identity is admitted again.
7. A `retract` acts only on an entry of its own group (or on a public entry when it is public itself); a `supersedes`
   likewise names a release of the same group. Otherwise the retract is invalid and the `supersedes` ignored. A
   retract of a `group`, `member`, `unmember` or `peer` entry is invalid, as one of a `device`, `revoke` or `retract`
   (§5): a founder removes a member with `unmember`, and a `peer` entry is replaced by a newer one.
8. A signing node sets `ts` as for registers (§5, Clocks) for `member`, `unmember` and `peer`.

A certificate is valid while the founder's device that signed it is valid (§5, rule 6). A founder who revokes a
device keeps the group entries it signed in the keep list, or its members lose their certificates.

### Invite links

`sazanami://join/<data>`, with `<data>` the unpadded base64url (RFC 4648 §5) of a deterministic CBOR map (§5):

```
invite = {
  "v":       1,
  "group":   bstr(32),     ; the group's ID
  "name":    tstr,         ; the group's name (shown before joining)
  "founder": bstr(32),     ; the founder's identity key
  "peer":    bstr,         ; the peer ID of the founder's group node
  "addrs":   [bstr],       ; at most 8 multiaddrs of that node
  "token":   bstr(16),     ; random, used once
  "expires": uint          ; Unix ms: 7 days after the invite was made
}
```

- One invite per person: an invite admits one identity, once. The founder's node keeps its open invites (the token,
  the name given, when it was made and expires) and refuses a token used before, cancelled, unknown or past
  `expires`. Only the identity a token admitted may present it again, while it is a member and before `expires` (its
  `Joined` answer may have been lost): a removed member does not come back with its old link.
- The link is at most 2,048 characters; the CLI and the API also take `<data>` alone. Unknown keys are ignored. A link
  that does not decode, or whose `v` is not 1, is refused.
- Only the founder makes invites. Members cannot.

### Joining

1. The invitee's node checks the link, records the group as `joining` and starts the group's node (below) with a new
   peer key. It signs its `peer` entry for the group.
2. It dials the founder's group node (`peer` and `addrs` of the invite) and, over a direct connection, sends
   `Join {group, token, entries}`: its `peer` entry and its identity's `device` and `revoke` entries.
3. The founder's node checks the entries without storing them (signatures, scope, a `peer` entry that names the
   node that asks), then the token. If the token is open and the identity is not a member, it stores the invitee's
   `peer` entry and its identity's `device` and `revoke` entries, signs a `member` entry for the invitee's identity
   (with the invite's name), marks the invite used, and answers `Joined {entries}`: the charter, the new
   certificate, the founder's own `peer` entries, and the founder's `device` and `revoke` entries. A refused `Join`
   stores nothing. A fault on the founder's side (its store cannot write) is answered `Busy`.
4. The invitee checks that the charter's ID is the group's, its author the founder of the link, the certificate is
   by the founder for its own identity; stores them; the group is `joined`. Both ends then sync the group's entries
   (below), which tells the invitee every member, and the other members the newcomer.

While the founder's node cannot be reached or answers `Busy`, the invitee's node tries again: after 30 s, doubling to
5 minutes, until the invite expires. A refusal (`used`, `expired`, `unknown`, `cancelled`), or the invite expiring,
ends the attempt: the group stays listed as `refused`, with the reason in `error`, until the user leaves it.

### Group nodes

The daemon runs the public node as before and, for each group it is in, one more libp2p node: the group's node.

- Its own peer key (`groups/<group>/net/node.key`), made when the node joins or founds the group: the peers of a
  group cannot link a member's group node to their public node, or to the member's other groups, by key.
- It listens on every interface, TCP and QUIC, on ports chosen at its first start and kept
  (`groups/<group>/net/listen`); when one is taken at a later start, it takes any free one. UPnP maps them when the
  `upnp` setting is on.
- No bootstrap list, no DHT (it neither announces, looks up, nor answers Kademlia), no mDNS. It knows its peers only
  from the group's `peer` entries, the invite, and what they report when connected.
- It dials every member's group node it holds a `peer` entry for: at start, when a new `peer` entry arrives, and
  every `sync_interval_secs` for those not connected.
- **Admission.** On a connection, a group node runs the group's protocols with the peer only when it holds a `peer`
  entry for that peer ID that counts (validity 5: the author is a member, the signer a valid device of the author).
  Every other peer gets only identify, ping, hole punching and `/szn/group/1`, over which it may present its
  credentials: `Admit {group, entries}` with its certificate and `peer` entry (and the charter, the founder's `peer`
  entries and the `device` and `revoke` entries they need). The node checks them before it stores any; if they
  make the peer's identity a member, it stores the certificate, the `peer` entry and the `device` and `revoke`
  entries they need (nothing of a peer it refuses) and answers `Admitted {fresh}`; `fresh: true` means the connection
  was opened before the peer was admitted, and the dialer opens a new one. A peer whose identity was removed is
  answered `Refused {reason: "removed", entries}` with the `unmember` entry (the identity of the `peer` entry held
  for the peer, else of the one it presents, checked but not stored: a removed member's entries are not kept);
  any other failure `Refused {reason}`.
  10 s after a `Refused` answer went out (time for the peer to read it), the node closes the peer's connections
  unless it admitted the peer meanwhile. A node dialling a group peer sends `Admit` once connected.
- `/szn/group/1` is a request-response protocol (CBOR, as §9) that runs only on direct connections, like the others;
  requests of at most 1 MiB, answers of at most 1 MiB, 30 s timeout. Its messages:
  `Join {group, token, entries}`, `Admit {group, entries}`; answers `Joined {entries}`, `Admitted {fresh}`,
  `Refused {reason, entries}`, `Busy`. `reason`: `unknown` (token), `used`, `expired`, `cancelled`, `not_founder`
  (a `Join` sent to a node that is not the founder's), `not_member`, `removed`, `wrong_group`, `bad_entries`.
- **Hole punching.** A group node offers its relay only to members (reservations from members' group nodes; a circuit
  only to a peer holding one), only for hole punching (DCUtR), and only while it is publicly reachable; AutoNAT asks and
  answers members only. A group node never carries records or audio over a relayed connection (§8). Two members that
  are both unreachable and have no reachable member in common cannot connect.
- **Sync.** The group's feed syncs over `/szn/feed/1` with each connected member every `sync_interval_secs`, after a
  join, and when the node signs a group entry. The session's authors are the founder and the group's members; the
  set is the group's entries by them (the charter with the founder's), as §9 says otherwise. No quotas apply.
- **Removal.** When a node holds an `unmember` entry for an identity, it closes its connections to that identity's
  group nodes and admits them no more. The `unmember` entry spreads to the other members by sync. The removed
  member's node learns it when it next tries to connect (`Refused {reason: "removed"}`); the group stays listed as
  `removed` with what the node held.
- **Downloads.** A download rebuilt from a group's record runs on that group's node: it asks the connected members
  (`Have`, §9), never the DHT, and nothing about it is announced. Its pieces are served from the group node's
  download store to members only, and the release is written into the group's folder (below).
- The `peer` entry's `addrs` are the node's listen addresses (every interface, loopback included), its confirmed
  external addresses and its relay circuit addresses; the node signs a new `peer` entry when that list changes, at
  most every 10 minutes.

What the public node never does with a group: send or take a group entry, announce or look up a group record's
version, TOC or feed, serve a blob that only group entries reference, serve a track from a folder not shared publicly
(§9, as before). A node in no group runs no group node and behaves as before.

### Sharing folders with groups

- A library folder is shared publicly (`shared`, as before), with a set of the node's groups, with both, or with
  nobody. A group's node serves (pieces, outboards, blobs, `Have` answers) only the tracks and files of folders shared
  with its group, its own download store, and the blobs its group's entries reference.
- Each group has a **group folder**, a library folder shared with that group only: by default
  `<download_dir>/Groups/<group name>` (path rules §10; a number is added when the name is taken), made when the node
  joins or founds the group. Downloads rebuilt from the group's records go there (`to` is refused for them). It may be
  moved (`POST /api/groups/{id}/folder`); the old folder stays a library folder, shared with nobody.
- Library folders nest: the deepest folder holding a file decides its sharing (§10), so the group folder inside a
  publicly shared download folder is not public. A library folder may not hold the node's data folder or lie inside
  it, unless it lies in the download folder (the data folder's `downloads`, with `--data-dir` or in the Android app
  until the user picks one), as a group folder there does.
- Signing a record for a group changes no sharing: the import view's `shared_with` says whether the release's
  folder is shared with the group, so the app can offer to share it (`szn import --sign --group` says how).

### Stored where

| What | Where |
|---|---|
| group entries (charters, certificates, revocations, `peer` entries, releases, notes, retracts of groups) | `store.sqlite`, the entries table, with their group; derived views as for public entries |
| the groups the node is in: ID, name, founder, the node's identity in it, state, group folder, the invite while joining | `store.sqlite` |
| the founder's invites (token, name, made, expires, used by, cancelled) | `store.sqlite` |
| which groups each library folder is shared with | `store.sqlite` |
| a group node's peer key, peer cache, listen ports and download store | `groups/<group ID in hex>/net/` (private folder) |
| a group's downloads | the group folder |

Leaving a group (`POST /api/groups/{id}/leave`) stops its node (its downloads not ended, and one a `get` was preparing,
become `failed`: "this node left the group <name>"), removes its `groups/<group>/` folder, its rows and its entries;
the group folder stays a library folder shared with nobody, its files untouched. A node removed from a group stops the
group's node too; the downloads it was running fail.

### Local API

Group IDs are given as 64 hex characters, a prefix of at least 8, or the group's name (any case) when one group has
it. A group summary:

```
{ "id", "name", "role": "founder" / "member",
  "state": "joining" / "joined" / "refused" / "removed",
  "founder": {key, fp, name}, "as": {key, fp, name},        ; the founder; the node's identity in the group
  "members": <current members, the founder included>, "online": <those connected now, the node's own identity
                                                      counted while the group's node runs>,
  "folder": <path> / null, "created_ms": <the charter's ts> / null, "joined_ms",
  "error": <why joining failed or waits> / null, "expires_ms": <the invite's expiry while joining> / null }
```

| Endpoint | Body or query | Answer | `szn` |
|---|---|---|---|
| `GET /api/groups` | | `{groups: [summary]}` | `group list` |
| `POST /api/groups` | `{name, as}` | summary | `group create <name> [--as]` |
| `GET /api/groups/{id}` | | summary with `members` (the list in place of the count), `invites`, `net`, `records` | `group show <id>` |
| `POST /api/groups/{id}/invite` | `{name}` | invite | `group invite <id> [--name <who>]` |
| `POST /api/groups/{id}/invites/{invite}/cancel` | `{}` | invite | `group cancel <id> <invite>` |
| `POST /api/groups/join` | `{link, as}` | summary | `group join <link> [--as]` |
| `POST /api/groups/{id}/remove` | `{key}` | member | `group remove <id> <key>` |
| `POST /api/groups/{id}/leave` | `{}` | `{left: id}` | `group leave <id>` |
| `POST /api/groups/{id}/folder` | `{path}` | summary | `group folder <id> <folder>` |
| `POST /api/groups/{id}/sync` | `{}` | `{peers, stored}` as `/api/sync` gives each peer | `group sync <id>` |

- `members`: `[{key, fp, name, role: "founder"/"member", state: "member"/"removed", since_ms, online, peers, you}]`,
  the founder first, then by name. `name`: the member's `peer` entry name, else the certificate's, else null.
  `since_ms`: the `ts` of the active `member` entry (the charter's for the founder). `online`: a group node of theirs
  is connected now. `peers`: their group nodes' peer IDs. `you`: the node's own identity.
- `invites` (the founder's node only; else `[]`): `[{id, name, link, created_ms, expires_ms,
  state: "open"/"used"/"expired"/"cancelled", used_by: {key, fp, name} / null, used_ms}]`, newest first. `id` is 16
  hex characters (the start of BLAKE3 of the token); a prefix of 8 or more is accepted. `link` is null once the
  invite is not open.
- `net`: `{peer, listen: [addr], external: [addr], connected: [{peer, key, addr, relayed}]}`, or null when the
  network is not running.
- `records`: how many visible records the group has.
- `POST /api/groups` makes the charter, the group folder and the founder's `peer` entry, and starts the group's node
  (when the network runs). `name` is required (1 to 100 bytes).
- `POST /api/groups/{id}/invite` (founder only): `name` (optional, at most 100 bytes) is who it is for; it goes into
  the certificate. The answer is the invite with its `link`.
- `POST /api/groups/join`: answers at once with the group `joining`; the node joins in the background (Joining,
  above). Refused (400): a link that does not decode or has expired, a group the node is in already.
- `POST /api/groups/{id}/remove` (founder only): `key` a member's identity key; signs the `unmember` entry. The answer
  is the member row (`state: "removed"`).
- `POST /api/groups/{id}/leave`: refused for the founder.
- Errors: 400 with `{"error"}` for an unknown group or invite, a founder-only action by a member, a bad name or key;
  503 for `sync` while the network is not running.

Elsewhere in the API:
- `GET /api/status` adds `groups`: `[{id, name, role, state, online}]`. `POST /api/sync` also syncs every group's
  node, and adds `groups: [{id, peers, stored}]` to its answer.
- `GET /api/library` gives each folder `groups` (the IDs of the groups it is shared with). `POST /api/library/add`
  takes `groups` (IDs as above): when given, the folder is shared with exactly those groups (`[]`: with none). Its
  `shared` is now optional: without it, a library folder keeps its public sharing, and a new folder is shared publicly
  unless `groups` is given. Its answer has `groups` (IDs), and `changed` is true when they changed.
- `POST /api/import/{id}/sign` takes `group`: the record is signed for that group, as the node's identity in it (an
  `as` naming another identity is refused). Without `group`, a record that supersedes a group record is signed for
  that record's group; a record superseding one of another scope (public for a group, or another group) is refused.
  Its answer adds `group` (`{id, name}`, or null). The import view adds `shared_with`: `{folder, public, groups}`
  (`groups`: IDs) for the library folder holding the release (as `sharing` picks it), or null when none does.
- `POST /api/note` takes `group`, and `as` must then be the node's identity in it. A note naming a group entry must be
  of that group: a public note on a group entry, or one of another group, is refused (it would show the entry's ID
  outside the group). `POST /api/retract` retracts in the entry's own group; a retract of a `group`, `member`,
  `unmember` or `peer` entry is refused. Both answers add `group` (`{id, name}`, or null).
- CLI: `szn import --sign --group <id>`, `szn note --group <id>`, `szn library add <folder> --group <id>` (repeated
  for several; `--no-groups` for none).
- `GET /api/show/{id}`, `GET /api/entries/{id}`: each entry has `group` (`{id, name}`, or null).
- `POST /api/get`: a download rebuilt from a group record (the `record` given, or the top-ranked one) is a group
  download (Group nodes, Downloads); `to` is refused for it. `GET /api/downloads` and the job answers add `group`
  (`{id, name}`, or null). `GET /api/uploads` lists what every node uploads: rows of a group's node add `group`
  (`{id, name}`; null for the public node's) and their `id` starts with the group's ID in hex and `-`. The transfer
  rates sum every node's, and the speed limits apply to each node.
- `GET /api/browse`: release rows add `groups`, `[{id, name}]`, the groups of the release's visible records (empty when
  they are all public, and for a local release). `show` also takes `public`, `unsigned` and `group:<id>` (full hex):
  when it lists one or more of them, only releases with a visible record of a listed kind pass (`public`: a public
  record), and the local releases (class `local`, no record) pass with `unsigned` only; when it lists none, every
  release passes as before. User rows add `groups`, the node's groups the user is a member of; a member with no profile
  the node holds is named as in `members`. The members are listed by default (`class` `member`, Library browsing), and
  `public` and `group:<id>` keep users as they keep releases: `public` the node's identities, followed, trusted and
  blocked keys and the authors of a visible public record, `group:<id>` the members of that group (`unsigned` keeps
  none). Track rows add `groups` (their release's).
- `GET /api/release/{id}`: adds `groups` (as the row) and `group` (the shown record's, or null); each `versions` row
  adds `group`; `folder` adds `groups`, and `reach` the groups any library folder holding a track of it here is
  shared with; its tracks add `groups` as track rows do.
- Authors (`author` of `GET /api/show/{id}`, `/api/entries/{id}`, `/api/search` and notes; `GET /api/key/{key}`): a
  key without a profile name the node holds is named as one of the node's groups knows it (as in `members`), and
  they add `groups`, `[{id, name}]`, the node's groups the key is a member of, when there is one. `szn show` and `szn
  search` show such an author as "<name> (member of <group>)", and a record or note of a group with "for <group>".
- `szn import --group <id>`: the review's last line says when the release's folder is not shared with that group (the
  record superseded, when it is a group's, likewise without `--group`).

## Appendix A. Golden test vectors

Byte-exact examples live in `tests/vectors/`, one JSON file per set, with byte strings in lowercase hex. They are
generated by an independent reference script (`tools/vectors/gen.py`, Python; setup and use in
`tools/vectors/README.md`) and cross-checked against third-party Rust crates (`crates/szn-vectors/tests/crosscheck.rs`).
Every crate's tests read them through the `szn-vectors` crate. Changing a vector is a format change and goes into this
spec in the same commit. Each file has a `description` of its fields.

| File | Contents |
|---|---|
| `pcm.json` | header, whole `S`, `pcm_id` and MD5 of `S` without header for 16-bit 44100 Hz stereo, 24-bit 96000 Hz stereo and 16-bit 48000 Hz mono; two FLAC files (16- and 24-bit, VERBATIM subframes) with the first decoder `i32` values (shifted, §2), the first samples and the `S` hash |
| `cd.json` | crc32, crc32_skip_zero, ar1, ar2 and `pcm_id` for a synthetic 3-track 44100/16/2 disc (first, middle with zero frames and zero left or right samples, last) and a 1-track disc; the image crc32 and crc32_skip_zero of each disc |
| `toc.json` | `toc_id` and the hashed bytes for the 3-track disc of `cd.json`, a 3-track audio CD, an enhanced CD (data track last) and a mixed-mode CD (data track first), with the first and last audio track |
| `version.json` | `version_id` and the hashed bytes for a 2-disc record with a track 0 (left out), and for the same tracks on one disc |
| `entries.json` | the three test keys; every entry type (`device` with and without label, `profile`, `release` cd and digital, `trust`, `untrust`, `block`, `unblock`, `note` metadata and same_release, `retract`, `revoke` with `keep` and with `keep_blob`): diagnostic notation, `entry_bytes`, `entry_id`, the signature and the wire array; the blobs they name (log, cue, playlist, pictures, thumb, tags snapshot, keep list) |
| `cbor_reject.json` | 21 encodings receivers must reject (unsorted keys, also nested; duplicate key; indefinite map, array, text and bytes; non-shortest integer and length; tag; half and double floats; `null`; `undefined`; other simple value; integer and byte-string keys; invalid UTF-8; trailing bytes; truncated; depth 17), each validly signed; 3 the check must pass (base entry, unknown key, depth 16) |
| `keys.json` | seed, public key, `szn`/`szd` text and both fingerprints for RFC 8032 test keys 1–3; 2 keys in all upper case a decoder accepts; 12 strings a decoder must reject, with the reason |
| `phrase.json` | the BIP-39 English list's SHA-256; BIP-39's eight 256-bit English vectors (entropy, words); the recovery phrase, seed, public key, `szn` text and fingerprint of RFC 8032 test keys 1–3; 6 texts a decoder accepts (all upper case, capitalised, mixed case; tabs, newlines and extra spaces; Windows line ends; no-break and ideographic spaces); 9 it must refuse, with the reason (23, 25 and 48 words, empty, only whitespace, an unknown word, a 4-letter prefix, a changed last word, two words swapped) |
| `dht.json` | each DHT key in §8 for fixed IDs |
| `outboard.json` | outboard bytes (or their BLAKE3) and root for inputs of 0, 1, 16384, 16385, 49152, 82020 and 1,048,592 bytes |
| `pieces.json` | `b0`, `b1`, `f0`, `f1` of every piece of four tracks (16-bit stereo over 4 pieces, 24-bit stereo over 3, a 16-bit `S` of exactly 2 MiB, a one-piece 24-bit track) and the grid of a 2,621,447-byte blob |
| `paths.json` | names and their mapped forms (§10); valid paths; invalid paths with the rule they break; sets of paths that collide (equal, or one a folder of another) and sets that do not; records' track and file paths, per disc with its layout, valid together or not (§5) |
| `backup.json` | a small backup of test key 1's identity (§10, Backups): the age secret and recipient derived from the key, the backup map's CBOR, the payload, the sealed plaintext signed by test key 2 as its device, the whole file (age's ephemeral key, file key and nonce fixed), and the same backup with an unknown field and with `v` 2 |
| `groups.json` | a group's entries (§13): the charter, `member` with and without a name, `unmember`, `peer` with and without addresses and name, a `release`, a `note` and a `retract` with `group`, as in `entries.json`; an invite's CBOR, its base64url text and link |
| `normalise.json` | search normalisation inputs and outputs (§11), including hiragana, half-width katakana, full-width letters and digits, the wave dash, long vowel and dash forms (U+2014 and U+2212 folded, `-` kept), case folding and whitespace |
