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
- Import review: every file shown; user names and e-mail addresses in logs and the tags snapshot highlighted;
  files can be dropped before signing.
- Identity: root key (optional passphrase, 24-word recovery phrase), device keys with neutral default labels,
  revocation with keep lists, several identities per node, joining an identity without its root key, profile, follow
  links, bech32m keys and 80-bit fingerprints.
- Curators: trust/untrust/block/unblock, notes (preferred, bad_rip, metadata, same_release, comment), supersede,
  retract, priority order, album groups from strong links, ranking with reasons, feed quotas.
- Library: shared/not-shared folders, scan, watch plus periodic rescan, caches, import of rip folders, ZIPs and store
  downloads, `whois`.
- Network: libp2p swarm, Kademlia provider records with our own SQLite record store and an announce budget,
  bootstrap (peer cache and built-in list), relays on public nodes for hole punching, IPv6, Negentropy feed
  sync with sessions, record lookup by track/TOC (local, peers, mirrors), pieces with outboards, partial seeding, peer
  exchange, several peers per download, upload limits, per-peer request limits.
- Downloads: resume after restart (persistent piece state), disk-space check, list and cancel, written files
  checked against `pcm_id`.
- Local search (SQLite FTS5 trigram, one normalisation for Japanese, Latin fields from folder names).
- Security: strict CBOR, entry validity rules, path rules, local API token and Host check, pure-Rust
  decoding of peer data with panic isolation and size caps, fuzzed parsers.
- Daemon with a local HTTP API; CLI on top; the desktop app on top of the same API (last).

v2: private groups (DESIGN, Privacy and private groups). No friend-to-friend mode.

Later:
- curator topics; the domain check; the fake-lossless warning; mainline DHT bootstrap (with a daily-rotating key);
  `duplicate` notes;
- node key rotation and private lookups;
- 8-bit, 20-bit, 32-bit, float and multichannel audio; lossy formats;
- gap-split aliases, offset-tolerant CD/digital matching;
- byte-exact rebuilds and torrent cross-seeding;
- CTDB, MusicBrainz and VGMdb lookups, Bloom filter exchange;
- album groups also joined by MusicBrainz release group (`ids.mb_release_group`): a CD rip and a digital purchase
  of one album are separate releases, and only the release group links them (SPEC §7 rule 3 uses `mb_release` only);
- our own Kademlia implementation (`/szn/kad/2`), batched providing;
- seek checkpoints for deflated ZIP members;
- log signature checks (may slip in if cheap);
- announcing single orphan tracks, tit-for-tat;
- HTTP seeds: a version fetched from a URL of FLAC or WAV files (loose or in a ZIP) on a plain web server or bucket,
  checked by decoding to the canonical PCM (any file with the same audio works, tags aside), then served to peers.
  The URL goes in its own signed, replaceable entry, never in the record (links die). Taken only from followed or
  trusted keys; https only, no private or loopback addresses, size caps; pure-Rust decoders only. Without a peer
  holding the outboard, a track is checked whole against its `pcm_id` once fetched.

## Owner's samples

`/workspace/sazanami/samples/` (read-only, never committed), as the scene shares them, in ZIPs:
- `cd/`: 7 releases, per-track FLAC 16/44 (libFLAC 1.3.3), EAC 1.6 logs in English (UTF-16LE, with checksum, secure
  mode, gaps appended to previous, null samples used in CRCs), cue sheets with Japanese characters replaced by the
  ripper's ANSI code page and naming `.wav` files, `.m3u`, `Cover.jpg` (also embedded in every FLAC), `Scans/`. Each
  ZIP has one top folder named like the ZIP. Mixed stored and deflated ZIP members (48 of the 77 FLACs deflated).
  Folder names follow `[YYYY.MM.DD] [Circle] [CATALOG] Title`.
- `digital/`: 4 Bandcamp ZIPs, FLAC 16/44 and true 24/44 (libFLAC 1.4.2), store tags (`COMMENT=Visit
  https://….bandcamp.com`), embedded cover, `cover.png`, one with extra artwork PNGs. No top folder in the ZIPs.

Verified on the samples (SPEC §2–§3), and again in A0 with the independent Python reference
(`tools/vectors/check_samples.py`): CRC32 = EAC Copy CRC on all 77 tracks; AccurateRip v2 on all 34 tracks with AR
results (no log carries a v1 value); `S` without header = FLAC's MD5 input on 105 16-bit tracks (77 CD, 28 digital)
and 46 24-bit tracks.

Not covered by the samples, so tests use synthetic or public fixtures: XLD logs, Japanese EAC logs, image + cue rips,
HTOA, mixed-mode and enhanced CDs, TAK/APE/WavPack, Shift-JIS cues, CP932 ZIP names, hi-res above 48 kHz, rejected
formats (20-bit FLAC, WavPack hybrid).

**Public log fixtures**: the OPS Logchecker repository (github.com/OPSnet/Logchecker, `tests/logs/`) has EAC logs in
several languages including Japanese, XLD and whipper logs, with expected parse results. The repository is released
under the Unlicense (public domain dedication). The logs are rip logs by third parties and may contain their folder
paths. A0 copied the EAC and XLD logs, unchanged, to `tests/fixtures/logs/ops/` (layout and expected results in its
`NOTICE`): 31 EAC and 8 XLD logs with Logchecker's expected result for each (`details/`), logs in Czech, Italian,
Japanese, Korean, Polish and Chinese with their English translations (`eac/utf8/`), and logs for the checksum check
with the expected state (`checksum_expected.json`). The Japanese logs have no deductions, so log scoring in Japanese
is tested on synthetic logs.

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
crates/szn-daemon     daemon, local HTTP API
crates/szn-cli        the `szn` binary
crates/szn-app        the `sazanami` binary: the desktop app (Qt 6 and QML through cxx-qt); README.md lists the
                      packages it needs and how to build and run it on Linux, Windows and macOS
crates/szn-sys        what differs by operating system (Linux, macOS, Windows): private files, free space, network
                      file systems, file names as bytes, terminal input and colours, background programs
crates/szn-vectors    test helper: loads tests/vectors (dev-dependency only); its tests cross-check every vector
                      against third-party crates
crates/*/fuzz         cargo-fuzz targets (outside the workspace)
tools/fixtures        synthetic rip generator
tools/uitest          seed.py, the seeded world the app's tests use
tools/apptest         tests of the desktop app (the real app, offscreen)
tools/smoke           one run of a built package's programs (CI: the AppImage, the Windows packages, the .dmg)
packaging             the Linux AppImage and the Windows installer (Inno Setup); built by .github/workflows/build.yml
tools/vectors         reference script for the golden vectors (Python), README.md for setup
tests/vectors         golden vectors (SPEC Appendix A)
tests/fixtures        small synthetic audio; logs/ops: public logs (NOTICE)
docs/                 DESIGN.md, SPEC.md, PLAN.md
```

Every third-party dependency is pinned to an exact version in the root `Cargo.toml` (`[workspace.dependencies]`) and
`Cargo.lock` is committed. Crates take them with `workspace = true`.

## CLI (target)

```
szn init [--passphrase] [--root-key-out <file>]   create the root key (to move offline), show its 24 recovery words
                                   once, and make this computer's device key
szn init --root-key <file> | --recover             set the node up with an existing identity: its root key file, or
                                   its 24 words (the root key file is written back)
szn identity list                  this node's identities (the main one first) and whether each can sign
szn identity new [--passphrase] [--root-key-out <file>]   another identity on this node (a group): root key, words
szn identity join <key> [--root-key <file> | --recover]   an identity made elsewhere: a new device key for it; without
                                   its root key, prints the device key and fingerprint for the founder's device add
szn identity words <root key file> the 24 recovery words of a root key
--as <identity>                    on commands that sign (and link, profile, device list|entries): act as another
                                   identity of this node, by key, start of its fingerprint, or profile name
szn device add|revoke|list|entries (add and revoke need the root key file; add shows the device's fingerprint and
                                   asks first, --yes skips; revoke --keep <entries…> | --keep-all)
szn daemon [--listen <addr>]       run the node
szn library add <dir> --share|--no-share | list | remove | scan | status   (add on a library folder sets its sharing)
szn import <dir|zip> [--digital --store <s> --url <u> --as-downloaded]   review, then sign a release record
           [--share|--no-share]    share its folder when it is not shared, or not (else asks y/n, or warns)
szn import --candidates            rip folders, ZIPs and store downloads found in the library
szn whois <file>                   records for a file (or a file inside a ZIP), log check results
szn search <text>
szn show <id>                      group, versions, records, ranking reasons, "also on"
szn log <entry> [--disc n]         print a log with its check results
szn get <version|entry|track> [<track>…] [--track N|D.N]… [--record <entry>] [--to <dir>] [--name <template>]
        [--extras <kinds> | --no-extras] [--skip <glob>]… [--embed-cover] [--zip] [--layout tracks|image]
        [--apply-corrections] [--replace]
szn downloads [cancel <id>]        list downloads with progress, or cancel one
szn follow <link|key> [--limit <size>] | unfollow | following [--order <keys…>]
szn limit <link|key> [<size>|double|default]   an author's feed limit (followed or trusted): show it, set it (500M,
                                   2G), double it, or put back the default
szn profile set --name --about --avatar
szn link                           my follow link
szn trust|untrust|block|unblock <key> [--reason r]
szn note <target> <kind> [--text] [--field K=v] [--other <target>]
szn retract <entry>
szn import <dir|zip> --supersedes <entry>
szn mirror on|off                  serve orphan lookups for every feed held, and announce the mirror key
szn download-dir [<folder>]        the download folder; with a folder, change it (written to the settings file)
szn status | peers
```

## Phases

### Phase A0: skeleton (one agent)

Before the parallel agents, one agent builds what they share:
- The Cargo workspace with every crate, compiling, with `cargo fmt`/`clippy`/`test` passing.
- Shared types and traits in `szn-model` (types, trait signatures and doc comments; no encoding or logic), which the
  other crates implement or call:
  - `id`: `PcmId`, `VersionId`, `TocId`, `EntryId`, `BlobHash`, `ContentId` (pcm_id or blob hash), with hex and
    `HexPrefix` (8+ characters) parsing; `PublicKey`, `KeyRole` (HRP), `Signature`;
  - `error`: `Error`, `Result`;
  - `audio`: `FileRef` (a file path, or a ZIP member with its raw name bytes); `TrackAudioFacts {pcm_id, format:
    PcmFormat {rate, bits, channels}, frames, md5, cd: Option<CdValues {crc32, crc32_skip_zero, ar:
    Option<AccurateRip {position, ar1, ar2}>}>}`, the AR values computed for the given first/last-audio-track
    position; `TrackShape`, `PieceAudio {first_frame, flac}`, `PieceBitmap`, `TrackHolding`; the traits
    `PieceSource` (which pieces a node holds, and piece k as `first_frame` + FLAC stream) and `PieceDecoder` (a
    received `PieceAudio` to bytes `[b0, b1)` of `S`, with the §9 checks);
  - `store`: the traits `EntryStore` (state, get, insert with its outcome, Negentropy items, bundles with the device
    and revoke entries, `Find` pages), `BlobStore`, `OutboardStore`, `AnnounceSource` (the provider keys to announce,
    with their §8 priority class);
  - `entry` and `release`: every SPEC §5 record type (`SignedEntry`, `Entry`, `EntryBody`, `Release`, `Note`, …);
  - `draft`: `ReleaseDraft` (what the importer hands to signing: record fields, tracks with their files and audio
    facts, blobs with their source, tags snapshot, review findings).

  All traits are blocking (`Send + Sync`); async code calls them through `spawn_blocking`. In-memory implementations
  of every trait (`szn_model::mem`, feature `test-util`) let each Phase A crate test against the others' traits
  before they exist.
- The golden vectors of SPEC Appendix A in `tests/vectors/`, generated by an independent Python script in
  `tools/vectors/` and cross-checked against the Rust crates named in DESIGN (`cargo test -p szn-vectors`).
- The public log fixtures (see above).
- Done criteria for each Phase A package (below).

Notes from A0 for Phase A:
- Toolchain: the system Rust (`/usr/bin`, 1.100). `cargo fmt` and `cargo clippy` find rustup proxies in
  `~/.cargo/bin` first, which ask for a nightly that is not installed; run `/usr/bin/cargo-fmt --all` and
  `/usr/bin/cargo-clippy clippy --workspace --all-targets -- -D warnings` instead. `cargo fuzz` (0.13.2, in
  `~/.cargo/bin`) works on the system compiler with `RUSTC_BOOTSTRAP=1 cargo fuzz run <target>` (checked with
  AddressSanitizer). Fuzz targets live in `crates/<crate>/fuzz/`, excluded from the workspace; corpora and artifacts
  are not committed.
- Checked in A0: libp2p 0.57.1 has every behaviour §8 and §9 need, and a Kademlia `RecordStore` of our own plugs in
  (`crates/szn-net/tests/libp2p_stack.rs`: two nodes over QUIC, request-response with CBOR, provider stored through
  the custom store). The `NetworkBehaviour` derive with AutoNAT v2 and ping needs `#[allow(unreachable_code)]`.
  `negentropy` 0.5.3 implements protocol V1 (0x61) with a frame size limit (`crates/szn-net/tests/negentropy_fit.rs`).
  rusqlite 0.43 (bundled) has FTS5 with the trigram tokenizer (`crates/szn-store/tests/sqlite_fts.rs`).
- ciborium's `Value` forgets definite/indefinite lengths and integer widths and reads `undefined` as null, so the
  strict check decodes to a `Value`, walks it (allowed types, text keys, duplicates, depth), and compares the
  re-encoding with the received bytes. The `bech32` crate alone does not check the HRP, the length or the padding
  bits; the key decoder does. `crates/szn-vectors/tests/crosscheck.rs` has working versions of both.
- The Cargo lint `unused_dependencies` is allowed in the root `Cargo.toml` while crates hold dependencies they do not
  use yet; remove the allowance after Phase A.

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
    announce budget, identify, mDNS, relay client and server (introductions only), DCUtR, AutoNAT v2, UPnP;
  - bootstrap (peer cache and built-in list);
  - the peer protocols in SPEC §9 against the A0 traits, including Negentropy sessions, Find pagination and peer
    exchange, with the fixed limits;
  - the download scheduler with partial seeding, per-peer limits, upload limits, persistent piece state, resume,
    disk-space check and cancel;
  - a local multi-node test harness (N nodes on localhost).

#### Done criteria per package

On top of the common ones. "Vectors" means every case of the file passes through the package's own code (not the
cross-check's). Tests that use the owner's samples read them in place and skip with a message when the folder is
missing. Trait implementations: A1 implements `PieceSource`, `PieceDecoder`, `OutboardStore` and `AudioAnalyzer`;
A3 implements `EntryStore`, `BlobStore` and `AnnounceSource`. Until the others' crates are merged, tests use
`szn_model::mem` or a fake. The importer (A2) reaches audio only through `AudioAnalyzer`; A1 implements it first, the
main session merges it into `main` as soon as it passes, and A2 then merges `main` to run its sample tests.

**A1 audio**
- Vectors: `pcm.json` (header, `S`, `pcm_id` and MD5 of every case; both `flac_inputs` decoded by A1's FLAC path to
  the listed samples and `s_blake3`), `cd.json` (crc32, crc32_skip_zero, ar1, ar2 of every track, and the image
  values, from bodies regenerated with `szn_vectors::lcg_samples`), `pieces.json` (every piece's bounds),
  `outboard.json` (A1's outboard bytes and root for every size).
- Samples: every track of the 11 sample ZIPs gives the same `pcm_id` read from the ZIP and unpacked; the STREAMINFO
  MD5 check passes on all 151 tracks; crc32 = Copy CRC on 77/77 and ar2 = log value on 34/34 (positions from the log
  TOC); `TrackAudioFacts` of every sample track has the right format (16 or 24 bits).
- Conversions made in scratch from a sample track (`flac -0`/`-8`, retag with metaflac, WAV, AIFF, ALAC, WavPack and
  back) keep the `pcm_id`; a 20-bit FLAC, a WavPack hybrid, a float WAV, a 3-channel file and a WAV with nonzero bits
  below the valid bits are refused with a reason.
- Pieces: for every piece of two sample tracks (one 16-bit, one 24-bit), the `PieceSource` output, put through
  `PieceDecoder`, gives exactly bytes `[b0, b1)` of `S` and passes the outboard; pass-through pieces (original FLAC
  frames) and re-encoded ones both do; a piece with a flipped sample, a wrong STREAMINFO, too many frames or a
  `first_frame` outside the §9 limits is refused.
- Tags snapshot: read from the sample FLACs, comments come back as raw bytes in file order, vendor and pictures
  verbatim (the CD samples' 0×0 pictures stay 0×0); re-embedding it into a re-encoded file and reading again gives the
  same snapshot.
- Rebuild writer: a draft-like record of each sample release rebuilt from pieces and blobs gives the same folder or
  ZIP shape (top folder or none), file names, `Scans/`, log, cue and playlist bytes, and every audio file decodes to
  its `pcm_id`; the image layout of the `cd.json` 3-track disc has the vector's image crc32.
- Fuzz targets: the FLAC piece decoder, the FLAC metadata (tags) reader, the ZIP reader.

**A2 rip**
- Vectors: `cd.json` (binding: synthetic EAC and XLD logs carrying the vector's CRCs and AR values bind to its
  `CdValues`, with the null-samples setting choosing crc32 or crc32_skip_zero; one changed value fails), `toc.json`
  (a synthetic log with each TOC gives the same TOC entries, lead-out and first/last audio track).
- OPS fixtures: all 31 EAC and 8 XLD logs in `originals/` parse; ripper, version, language and "combined" match
  `details/` for every log; the score and deduction list are compared with `details/` and every difference is listed
  in the test with its reason (Sazanami's scoring may differ from Logchecker's, but not silently). Each translated
  log in `eac/utf8/` parses to the same TOC, per-track CRCs, AR results and settings as its English version. Whether a
  log carries a checksum line matches `checksum_expected.json` (present = `checksum_ok` or `checksum_invalid`).
- Japanese EAC logs with deductions: synthetic, made from the Japanese fixtures as templates; each deduction found.
- Owner's logs (read in place): the 7 EAC logs parse with 77 Copy CRCs, 34 AR v2 results, null samples used, gaps
  appended to the previous track; their TOCs give one `toc_id` per disc.
- Cues: separate and embedded, INDEX 00/01, HTOA, data tracks, Shift-JIS, UTF-8 with and without BOM, UTF-16; the
  owner's lossy-ANSI cues naming `.wav` files map to the FLAC tracks.
- Importer: each of the 11 sample ZIPs gives a `ReleaseDraft` with the right kind, `folder` (ZIP name), `container`
  (one top folder for the CD ZIPs, none for Bandcamp), a role for every file, the scene name parsed (date, catalog,
  Latin title), tracks numbered, and no review finding on the ripper's plain paths in the EAC logs or on the Bandcamp
  URL comment (once both were highlighted). A synthetic ZIP with CP932 names (no UTF-8 flag) decodes them and keeps
  the raw bytes; members with an absolute or `..` name are refused. Synthetic image + cue rips (A1's generator) slice
  into the same `pcm_id`s as the track rip of the same disc. Name mapping calls A3's function (until merged, a test
  stub checked against `paths.json`).
- Fuzz targets: the EAC and XLD log parsers, the cue parser, ZIP name decoding.

**A3 model and store**
- New vector cases, added to `tools/vectors/gen.py` and the cross-check with the SPEC rules settled after A0: an
  all-uppercase key accepted (§1); a name mapping to empty becomes `_`, `COM¹` and `LPT³` reserved (§10); a track path
  equal to a file path and `a` with `a/b` invalid (§5); U+2014 and U+2212 folded, `-` not folded (§11).
- Vectors: `entries.json` (each entry built from the typed `Entry` encodes to `entry_bytes`, signs to `sig` and
  `wire`, and decodes back to the same `Entry`; the tags snapshot and keep-list blobs encode byte-exact),
  `cbor_reject.json` (all 21 refused by the strict check, the 3 `accept` cases pass; through `EntryStore::insert`
  the rejects give `Rejected(Encoding)`), `keys.json` (key text and fingerprints; the 12 invalid strings refused with
  the reason), `version.json` and `toc.json` (`version_id` and `toc_id` functions in `szn-model`), `paths.json` (the
  path check with the vector's reasons, the mapping, collisions), `normalise.json`.
- Validity: each rule of SPEC §5 (Validity 1–8, the release conditions, supersedes, retract, clocks and registers,
  keep lists and keep-list blobs arriving late) has a passing and a failing case; a property test that random entries
  survive encode → decode → encode unchanged.
- Store: the SQLite `EntryStore`, `BlobStore` and `AnnounceSource` pass the same tests as `szn_model::mem` (a shared
  test function per trait); databases only in `tempfile`; FTS: Japanese titles found by 2-character (`LIKE`) and
  longer (`MATCH`) queries in hiragana or katakana, full- or half-width, and by Latin titles.
- Trust and ranking: §6 sets (priority order, one level, block beats trust, own follows beat blocks), quotas, §7
  group edges and ranking order with reasons, each on hand-made entries signed with the `entries.json` test keys.
- Fuzz targets: the entry decoder (strict CBOR to `Entry`), the tags snapshot and keep-list decoders, the key text
  decoder.

**A4 net**
- Vectors: `dht.json` (the four keys), `pieces.json` (the scheduler's piece bounds and the receiver's cut),
  `outboard.json` (outboards fetched in slices are checked against the root and `size`), `entries.json` (the wire
  arrays go through `/szn/feed/1` and `/szn/recs/1` unchanged).
- Harness: N nodes on localhost (data dirs in `tempfile` or `/home/dev/.cache/sazanami/<name>/`), each test with
  QUIC and with TCP, IPv4 and IPv6:
  - feed sync of 10,000+ entries converges both ways within `frame_size_limit`; session limits enforced;
  - `Find` over more than 200 matching entries pages with the cursor, `authors_first` first;
  - `Have` with bitmaps and at most 30 other peers;
  - a release downloads from two peers at once; a peer sending a bad piece or outboard is dropped and the download
    finishes from the other; a third node fetches pieces from the second while it is still downloading;
  - a node killed mid-download resumes without fetching verified pieces again; cancel deletes pieces and partial
    files; a download larger than the free space is refused before it starts;
  - limits: a request over 1 MiB is refused, the 9th inbound request at once gets busy, a timeout is not counted as
    a failure;
  - DHT: provider records go through the SQLite record store with the 20-per-key replacement rule, per-peer and
    per-IP caps and budget eviction; the announce budget drops keys in the §8 order; a node reachable only through a
    relay on another harness node is reached.
- AutoNAT v2, DCUtR and UPnP are enabled and compile; their real tests are Phase C.
- Fuzz targets: every request and response decoder of §9, and the `PieceAudio` receiver.

### Phase B: integration (one or two agents)

`szn-daemon` and `szn-cli`: wire the crates, the local HTTP API (token, Host check, `--listen`), every
CLI command including the import review and `downloads`, end-to-end tests with the harness and the owner's samples.
`tools/e2e/e2e.py` runs acceptance checks 1–17 and 29 below (13–17 from Phase B2) with local daemons driven through
`szn` (its header gives the command); `crates/szn-daemon/tests/api.rs` tests the API over HTTP.

### Phase B2: identities (after Phase B merges)

The command names above are settled by this phase.

- **Recovery phrase.** Every root key can be written down as 24 words (BIP-39 English list) and restored from them.
  `szn init` shows the words once. Device and node keys need no backup: a lost device key is revoked and replaced
  with the root key, and a lost node key is made again.
- **Several identities per node.** One node holds a device key for each of its identities, in the same data folder
  and on the same ports. Commands that sign take `--as <identity>`. Browsing, search, ranking and downloads use the
  main identity's follows, and every identity of the node counts as followed. The node announces every identity's
  feed, which shows they share a node (accepted). One identity can still run on several nodes.
- **Joining an identity without its root key** (group admins):
  1. The founder creates the group identity and keeps its root key private.
  2. An admin's node joins with the group's `szn1…` key. It makes a new device key for it and prints the public
     `szd1…` key. The admin sends that key to the founder, and they check its fingerprint another way.
  3. The founder adds that device key with the root key (`szn device add`). The admin's node picks it up at its next
     sync and can then act for the group.

  Removing an admin: the founder revokes that device key. The admin never held the root key, so they cannot come
  back on their own.
- **Import from a folder that is not shared** (owner, 2026-12-01: "warn and then ask with a y/n"). Other people can
  only download a release whose files sit in a shared library folder. When `szn import` gets a rip that is not in one,
  it says so and asks `y/n` whether to share the folder, naming the exact folder it would share. Without a terminal
  (scripts, `--json`) it only warns; a flag answers the question ahead of time.
- DESIGN.md (Identity), SPEC.md (phrase encoding, data folder, API) and the CLI list above are updated with it.

### Phase C: real network

1. VM and the owner's desktop on the LAN: mDNS discovery with no bootstrap, follow and sync, downloads both ways and
   a swarm to a third node, resume after a kill, throughput against the link.
2. Over the internet, through a publicly reachable node (a rented box with a public address, bootstrap and data
   relay) and a rented box behind NAT: AutoNAT verdicts, relays and hole punching between each home machine and the
   box behind NAT, DHT lookups of version, TOC and feed keys, follow, sync and downloads both ways with synthetic
   rips only, the path of each transfer, a path that breaks during a download, and UPnP on the owner's router.
3. `tools/nettest/` runs checks 18 to 28 below on any set of machines (ssh or local) from a hosts file.

### Phase D: UI (after the owner confirms Phase C)

A local web page served by the daemon: library, search with thumbnails, release page (versions, records, cover and
scans, log viewer with check results, ranking reasons, suggested corrections, "also on" links for shared tracks),
import review, downloads (progress, cancel), follows and curators, identity (follow link, devices). Short explanations
of "version", "record", "trusted" and "unknown" where they appear. A first-run view for a user who follows nobody yet:
their own library and orphan lookups first.

Built into the binary: `szn daemon` serves the page at `/`, plain HTML, CSS and JavaScript from
`crates/szn-daemon/ui/` with no build step, over the local API plus a few routes for the page (SPEC §10). The import
review asks the share question, the download dialog offers the choices of `szn get`, and a "Sign as" menu picks the
identity for actions that sign (`--as`). `crates/szn-daemon/tests/ui.rs` tests the headers, the login and the
picture and text routes; `tools/uitest/uitest.py` drives the page in a headless Chromium against local nodes seeded
by `tools/uitest/seed.py` (made-up releases, some with markup and odd Unicode in every peer field), through every
page and the main actions, and saves screenshots in both themes at desktop and phone widths. The page, its login
links and session cookies were removed once the desktop app's new UI (Phase D2) replaced it: the API takes only the
token.

### Phase D2: native app

The owner asked for the UI as a native desktop app, not a web page: `sazanami` (`crates/szn-app`). It has every
page and action of the Phase D web page (since removed): library and search with thumbnails, the first-run
view, release pages (versions, records, ranking reasons, cover and scans, the log viewer with check results,
suggested corrections, "also on", notes), import review with the share question, downloads (with the choices of `szn
get`, progress and cancel), follows and curators (with the feed quota warnings and "Double the limit"), identity
(follow link, devices, identities, "Sign as"), library folders, and the short explanations of "version", "record",
"trusted" and "unknown".

Toolkit: Qt 6 from Rust through cxx-qt (KDAB), with QML and Qt Quick Controls (Fusion style, the system's fonts,
light and dark from the system with a switch); every crate pinned; the system's Qt linked dynamically. The app is a
client of the local API only, through `szn-daemon`'s client (the folder's token); it starts the node's daemon when asked and stops only a daemon it started. Building `szn` alone
(`-p szn-cli -p szn-fixtures`) needs no Qt.

Peer data is shown only as plain text: text goes only through the app's components that force `Text.PlainText`,
and `src/qml_check.rs` (a unit test) fails on any QML text element without it, on rich text, on URLs opened, on QML
or pictures loaded from anywhere but the app's resources. Pictures come only from `/api/image` and are decoded in
Rust (JPEG and PNG decoders only, size and allocation limits).

First start: a data folder without a node shows a setup instead of the pages. (1) The identity: a new one (the app
runs `szn init`, shows the 24 recovery words once, and writes the root key file where the user picks, default
`~/sazanami-root.key`, with an optional passphrase), or one the user has, from its words (`szn init --recover`) or its
root key file (`szn init --root-key`); the app then starts the daemon. (2) The profile name and the download folder
(a node setting, `POST /api/settings`, also on the Identity page). (3) Someone to follow, by follow link. (4) The music
folder, added as a library folder after the share question. (5) The rips found there: each looked up; those signed
by someone already are listed as known, the others are ticked, and Sign goes through the ticked ones one import
review at a time (Sign, or Skip for one). Every step after the first can be skipped; the setup ends on the library.
"Add an identity" on the Identity page runs the identity part again on the running node (`szn identity new|join`),
then asks the new identity's name. The words and the passphrase reach `szn` only through its standard input and
environment, and are kept in no log or file but the root key file.

Tests: `tools/apptest/apptest.py` runs the real app offscreen (`QT_QPA_PLATFORM=offscreen`, Qt Quick's software
renderer) against the world `tools/uitest/seed.py` seeds, driving it through a test-only control channel (`--control`:
one JSON command per line on stdin, answers on stdout, with Qt's QML test events for clicks and keys). It covers the
first-start setup from an empty data folder (every way to the identity, every step done and skipped, the words compared
with `szn identity words`, no word or passphrase in any log or file), every page and the main actions (connecting,
starting and stopping the daemon, follow, the quota warnings and their buttons, import review and sign
with the share question, start and cancel a download, act as a second identity), walks the live item tree for any text
element not in plain text, fails on QML warnings in the app's log, and saves screenshots of every page in light and dark
at 800×600 and 1440×900, at device pixel ratio 1 and 2.

### Phase E: private groups (v2)

As DESIGN, Privacy and private groups, says; formats and routes in SPEC §13. Backend in five steps, each its own
commit: (1) SPEC and DESIGN; (2) create, invite, join with a certificate, group nodes that admit only members, CLI;
(3) records signed for a group, synced among members only, in the library pages; (4) folders shared with groups,
downloads inside a group into its folder; (5) removing a member. The app's pages come in parallel, against the
routes of SPEC §13.

Done when, on three local nodes (a founder and two members) with the owner's samples: the founder makes a group and
two invites, both members join; an album signed for the group shows on both members and on no public-only node, and
is not on the DHT; a member downloads it into the group folder, and the public node does not announce or serve it;
an invite used once is refused a second time; a removed member is refused afterwards; a node in no group behaves as
before.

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
   verifies, the log CRCs match the new files, and the folder (and with `--zip` the ZIP, with or without a top folder
   as the original) has the original folder name, file names, `Scans/`, log, cue, playlist, tags in the original
   order with the original vendor string, and the embedded cover.
4. **Partial seeding**: node 4 starts downloading while node 3 is still downloading, finds node 3 through the DHT or
   peer exchange, and gets pieces from it.
5. **Curator**: node 3 follows a curator node that trusts node 1 and blocks node 5; node 3 sees node 1's releases in
   search and not node 5's; a `bad_rip` note reorders versions; a `metadata` note shows on the release page and fixes
   tags only with `--apply-corrections`; supersede and retract hide old records; with two curators disagreeing, the
   priority order decides. A best-of sharing a track with a sample album stays a separate album, with "also on".
6. **Digital**: each Bandcamp sample imports with store and original hashes; a second import of the same ZIP from
   another trusted key shows as corroboration; the 24-bit samples keep 24 bits; a `--zip` rebuild has no top folder.
7. **Image rips**: an image + cue fixture matches the same release ripped as tracks, and `--layout image` rebuilds an
   image whose log range CRC matches.
8. **Devices**: one identity on two nodes publishes from both; revoking one device drops its later entries and keeps
   the listed ones; a retract signed by the revoked device changes nothing.
9. **Search**: Japanese titles from the samples are found by 2-character and longer queries, in hiragana or
   katakana, full-width or half-width, and by the Latin title from the folder name.
10. **Downloads**: a daemon killed mid-download resumes without fetching verified pieces again; a cancelled download
    leaves no files behind; a download larger than the free space is refused before it starts.
11. **Import review**: importing a sample shows every file, and does not highlight the ripper's plain paths in the
    EAC log (only user names and e-mail addresses are highlighted).
12. **Download layouts**: a templated album download with `[...]` around a missing label leaves no empty folder; a
    single track downloads into its album folder with the extras, and a second one into the same folder leaves them
    as they are; a fixed folder gets no extras; `--extras`, `--no-extras` and `--skip` pick the extras;
    `--embed-cover` puts the cover in a track without one; a template giving two tracks one path is refused before
    anything is fetched.
13. **Recovery words**: the 24 words `szn init` shows restore a byte-identical root key file on another node (typed
    at a terminal, or read from standard input for a group's key); an encrypted root key file shows the same words;
    a wrong word is refused.
14. **Two identities on one node**: a node publishes a release as its main identity and one as a group (`--as`); a
    follower of both sees each under its own author; the node itself counts the group as followed (a release only the
    group signed shows its record followed, with one trusted author).
15. **Joining a group**: an admin's node joins the group without its root key and refuses to sign as it; the
    founder's `szn device add` shows the fingerprint the admin's node printed; after its next sync the admin's node
    publishes as the group and a follower of the group sees it.
16. **Removing an admin**: the founder revokes the admin's device key; an entry the admin signs afterwards is revoked
    at the follower, what was kept stays valid, and the admin's node refuses to sign as the group.
17. **Import from a folder that is not shared**: without a terminal `szn import` warns and does not share; `--share`
    shares; at a terminal `y` shares, `n` and Enter do not; `--no-share` does not ask.

18. **Bootstrap**: a new node given only the public node's address connects to it and fills its routing table.
19. **Reachability**: the public node, and a home machine whose UPnP mapping peers on the internet can dial, are
    public; a node behind NAT, and a home machine whose firewall drops what the router forwards, are private (the
    mapping is withdrawn); peers on the same LAN never confirm a public address.
20. **Relay**: a private node holds a reservation on a public node and its circuit address goes out with identify.
21. **Feeds over the DHT**: nodes that follow each other (and nothing else connects them) find each other's feeds
    through the DHT and sync.
22. **Paths**: two NATed nodes on different sites connect through a relay, then directly by hole punching; no
    connection across sites uses a private address.
23. **Downloads over the internet**: downloads complete both ways between a home machine and the node behind NAT,
    direct and hole punched, each with its path and speed; with hole punching off, a peer reachable only through a
    relay fails as such.
24. **TOC lookup**: `szn whois` on a copy of a release finds the record of a node it does not follow.
25. **Resume**: a download survives a kill of the downloader, a stopped source, and a direct path that breaks (it
    goes on once a direct path is back, or from another source).
26. **LAN**: nodes on two machines of one LAN find each other by mDNS with no bootstrap, sync and download both ways,
    and a third downloads from both at once.
27. **UPnP**: a node maps its port on the router, a node on the internet connects to the mapped address, and the
    mapping is gone once the daemon stops.
28. **Throughput**: downloads against a plain TCP transfer on the same path.

29. **Feed quotas**: a follower sets a small limit for an author (`szn follow --limit`, `szn limit`); near it,
    `szn sync`, `szn status` and `szn following` say so with what is used and the limit; over it, the author's
    retract and the revoke of a stolen device still arrive and a new release does not; after `szn limit double` the
    release arrives without a restart, and `szn limit default` puts back the default.

## Open questions for the owner (not blocking Phase A)

- Licence for the repository.
