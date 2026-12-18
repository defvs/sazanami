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
- The layout without the header is exactly what FLAC hashes for its built-in MD5, so every FLAC file carries a free
  check of its own `pcm_id` input. Import checks it, and the library uses it as a cache hint.
- Bits are the source's declared valid bits, stored as plain integer values. v1 takes 16-bit and 24-bit, mono or
  stereo; 8-bit, 20-bit, 32-bit, float and multichannel audio are rejected. Nothing is measured: a 24-bit file of
  16-bit audio stays 24-bit (a different version, like another pressing).
- BLAKE3 is a Merkle tree inside, so the same hash verifies any piece of a track during transfer (bao).
- CD tracks also carry the CRC32 used by EAC/XLD logs and the AccurateRip v1/v2 CRCs. These link our data to logs
  and to the AccurateRip and CTDB databases. The formulas reproduce every value in the owner's sample logs.
- Each track in a record also carries the size and BLAKE3 of the **original file** as imported. For digital purchases
  that is the store's file; for rips, the ripper's file. It enables corroboration (two buyers with identical files)
  and, later, byte-exact rebuilds.
- Lossy files (MP3, AAC) are out of the MVP. Later: a hash of the audio frames with tags stripped.

## Releases, versions, album groups

- A **release record** describes one rip or one purchase: kind (`cd`, `digital`, `vinyl`, `cassette`, `other`),
  discs, tracks (`pcm_id` each), every other file of the release (log, cue, playlists, cover, scans) as
  content-addressed blobs with their relative paths, the original tags, the ZIP shape it came in, and claimed
  metadata.
- A **version** is a list of track `pcm_id`s. Two records with the same audio share a version, with no merging step.
  `version_id` = hash of the ordered track list. Hidden track one audio (track 0) stays in the record but is left out
  of `version_id`, because many rips skip it and it is often silence; leaving it in would split one disc into two
  swarms.
- An **album group** is computed locally from strong links only: the same version, the same TOC, the same
  MusicBrainz or VGMdb ID, or a trusted curator's `same_release` note. Only records by trusted keys make links.
- A shared `pcm_id` never groups albums. Identical audio on two albums (a best-of, a compilation, a reissue) is
  expected and good: those tracks share one swarm. In the UI the shared track appears in each album with that album's
  own metadata and log status, and an "also on" link to the other albums.
- Catalog numbers alone never group albums: doujin catalog numbers collide.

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
so they are usually separate versions. Without a shared TOC or ID they join one group only through a curator's
`same_release` note. Offset-tolerant matching (as CTDB does) comes later.

## Rip records and verification

Records point at tracks by `pcm_id`. A user with a renamed, retagged track and no log asks "which records mention
this `pcm_id`?" and gets the whole release back: log, cue, tags, cover, scans.

No record field is trusted as "100%". Each client checks:

1. **Log score**: parse the log (EAC in English and Japanese, XLD; more later) and score it with rules modelled on
   the community log checkers. The result is a score plus the list of deductions.
2. **Binding**: the log's per-track CRC (or range CRC for image rips) equals the CRC32 of the actual PCM. This proves
   the log belongs to these tracks. Before the user holds the audio, binding can only compare the log with the
   record's claimed CRCs, so it counts only for records by trusted keys.
3. **TOC**: the TOC in the log equals the record's TOC.
4. **AccurateRip** (optional, on by default): look the TOC up and compare v1/v2 CRCs. Independent confirmation.

Limit: EAC and XLD log signatures have been reverse-engineered, so a forged log with correct CRCs is possible. The
defences are the AccurateRip match and independent trusted rips with the same PCM. Signature checks are informational.

**Digital releases** have no log. Their evidence: the store and URL, the original file hashes (when the importer says
the files are as downloaded), and corroboration by trusted buyers.

## Tags and artwork

- At import, the app takes a **tags snapshot** of every audio file: every Vorbis comment as raw bytes in its original
  order, the raw vendor string, the FLAC CUESHEET block, and embedded pictures (stored once each as blobs, by hash;
  the CD samples embed the same image as `Cover.jpg`). Raw bytes, because old Japanese rips sometimes hold Shift-JIS
  in Vorbis comments, and tag libraries drop or reorder what they do not understand.
- Every non-audio file of the release is kept with its **relative path**: `Cover.jpg`, `Scans/Back.jpg`, the `.m3u`,
  the log and cue. The release's original folder name is kept too, and for ZIPs the ZIP's name and whether it had a
  top folder (the scene's CD rip ZIPs do; Bandcamp ZIPs do not).
- A download rebuilds the release as it was published: same folder name and layout, same file names, same tags in
  the same order with the same vendor string, same embedded pictures, same scans. It is written as a folder, also
  when the release was published as a ZIP; optionally as that ZIP, the way the scene shares releases. A name
  template lays the tracks out otherwise (`%label%/%artist% - %album%/%tracknum%. %track%`, with foobar2000-style
  `[...]` parts left out when empty), single tracks can be downloaded into the same layout, and the log, cue, scans
  and other files go into the album's folder when it has one of its own.
- Corrections from followed curators (`metadata` notes) are not applied by default. A setting applies them on top of
  the original tags. The release page always shows them.
- The importer also makes a small **thumbnail** (about 15 KB) from the cover for search results and lists.
- **Import review**: before signing, the importer sees every file of the release, the log and the tags snapshot, with
  what is likely personal highlighted: a user name (the folder after `Users` or `home` in a path) and an e-mail address.
  Logs often hold the ripper's Windows paths, with the user name, and cannot be edited without breaking their checksum;
  store ZIPs may hold buyer-specific files. Plain paths and URLs are not highlighted: nearly every log holds paths, and
  a long list of them hid what mattered. The user can drop a file before signing, fix the release's details, and fix the
  tags of any audio file or set one tag on all of them.
- **Tag fixes** go into the record's tags snapshot, so everyone who downloads the release gets them. A setting, on by
  default, writes them into the user's own files too: only the changed tags, through a copy beside the file that is
  decoded and checked to hold the same audio (same `pcm_id`) before it replaces the original; a ZIP is rewritten
  with its other members copied as they were. With it off the files are never touched. Either way a store download
  whose tags were fixed is no longer "as downloaded". A format whose tags cannot be written safely keeps its file and
  takes the fix in the record only.
- Editing a published release opens the same review on its folder or ZIP, filled from its record; signing it signs a
  record superseding the old one. The tracks' audio hashes do not change with tags, so the library keeps one entry.
- Files are never byte-identical to the original (the audio is re-encoded); the audio, tags, pictures and every
  other file are. Byte-exact rebuilds (re-encoding with the same libFLAC version and settings, checked against the
  original file hash) come later; they would also allow cross-seeding the scene's torrents.

## Identity

- An identity is a **root key** (ed25519). Its public key is the ID. It is kept offline; it only signs device keys
  and revocations. Its file can be encrypted with a passphrase.
- Each computer has its own **device key**, signed by the root key. Device keys sign entries. One identity can run on
  several computers at once without conflicts. Device labels are public, so the default label is empty; the UI shows
  the device's fingerprint.
- A lost or stolen computer: the root key revokes that device key, listing which of its entries stay valid.
  Revocation is permanent. A device can never retract a revocation or authorise another device. Losing the root key
  loses the identity (followers must follow a new one).
- The root key can be written down as 24 words (the BIP-39 English list) and restored from them. `szn init` shows
  them once; `szn identity words <file>` shows them again from the key file. Device and node keys need no backup: a
  lost device key is revoked and replaced with the root key, and a lost node key is made again.
- **Several identities on one node** (a person and a group they run, say): the node holds a device key for each, in
  the same data folder and on the same ports. Commands that sign take `--as <identity>` (its key, the start of its
  fingerprint, or its profile name). The identity `szn init` set up is the main one: browsing, search, ranking and
  downloads use its follows. Every identity of the node counts as followed, like the main one, even before it can
  sign or after its device key is revoked: on the founder's and the admins' nodes, the group's records, trust lists
  and notes count without a follow. The node announces every identity's feed, which shows they share a node;
  accepted. One identity can still run on several nodes.
- **Joining an identity without its root key** (group admins): the founder keeps the group's root key. An admin's
  node joins with the group's `szn1…` key (`szn identity join`), makes a new device key for it and prints it with its
  fingerprint; the founder's `szn device add` shows the same fingerprint before adding it, and the two compare it
  another way (phone, in person). The admin's node picks the `device` entry up at its next sync and can then sign as
  the group; before that, signing as the group is refused with a message saying it waits for the founder. Removing
  an admin: the founder revokes that device key, and every node rejects the entries it signs after that. The admin
  never held the root key, so they cannot come back on their own.
- **Backups**: the words bring the identity back, and other nodes send back what they hold of its feed, but not what
  the node keeps for itself: follows and their order, author limits, private groups (a founder's own group and its
  invites), library folders and their sharing, settings, the other identities, and its own entries when no node that
  holds them is online. A backup file holds those, encrypted to the identity's own key (age, X25519 from the ed25519
  key), so the node can write one on its own, daily and after changes, and only the root key opens it: no password
  to forget, and nothing a stolen copy gives away without the words. It holds no private key. Restoring appends and
  adds, never removes; settings and folders are put back on a new node and are a choice on a running one. A restore
  can also revoke the old install's device key, keeping what it signed. On Android the same file goes into Android's
  own backup (Google's or Seedvault), the node's data staying out of it.
- Keys are written in bech32m (`szn1…`), so a typo is caught by the checksum.
- The **username** is a label in the profile, not unique. The app always shows it with something that pins the key:
  an 80-bit fingerprint (16 characters; shorter ones can be matched by grinding keys), or "followed by N you follow".
- **Follow links** carry the key. Curators post them where their community knows them.
- **Nicknames**: the user can rename any key locally.
- The network (libp2p) node key is separate from both, so transport and identity can change independently.

## Trust and curators

- A **curator** is any key whose trust entries people choose to apply. Following a key copies its feed and applies
  its trust lists and notes.
- Curator entries: `trust`, `untrust`, `block`, `unblock`, and notes: `preferred`, `bad_rip`, `metadata`
  (corrections), `same_release`, `comment`.
- **Trusted set** = keys I follow + keys trusted by keys I follow (one level), minus blocked keys. My own identities
  (every one my node holds) count as keys I follow. A block from a followed curator wins over another curator's
  trust; my own direct follow wins over any curator's block.
- The user orders the keys they follow; when two disagree (metadata corrections, preferred versions), the higher one
  wins. Ranking notes and corrections count only from followed keys; `same_release` notes from any trusted key link
  albums.
- Latest-wins entries (trust, block, profile) use the signer's clock, which can be wrong. Receivers ignore entries
  dated more than 10 minutes in the future, and a signing client always dates a new entry after the identity's last
  entry on the same subject, so the user's last action wins across devices.
- No global reputation: anyone can make keys, so reputation would be gamed. Trust is always local.
- **Unknown signers count for nothing in ranking.** Anyone can make 100 keys to fake agreement. They are shown, marked
  unknown, and their claims (log, CRCs, AccurateRip values) never make a version "verified".
- **Log stealing** (re-signing someone else's log): the same log blob under two keys shows the trusted or
  first-seen signer. Cannot be fully prevented without timestamps.

### Ranking versions

Default order, with the reasons shown to the user:

1. A followed curator's `bad_rip` note sends a version to the bottom, flagged.
2. A followed curator's `preferred` note sends it to the top.
3. Verified accurate (AccurateRip match on all tracks, or a bound log scoring 100).
4. Number of distinct trusted authors (people, not their devices).
5. Best log score.

## Superseding and retracting

- Only the author can replace their own record: a new record with `supersedes: <old entry>` (fix a typo, add scans).
  Apps hide the old one while a non-retracted replacement exists.
- `retract` hides one of the author's own entries (not device entries, revocations or other retractions).
- Nobody can change or delete another key's records. "A better rip exists" is ranking, not superseding.

## Distribution

- Each identity publishes **standalone signed entries**, not a chain. Each entry is valid on its own, so it can be
  passed along alone (orphan lookups) and two devices can post at once. A device's entries always travel with that
  identity's device and revocation entries, so a revoked device is recognised everywhere.
- Entries are strict deterministic CBOR: a receiver re-encodes each entry and rejects it unless the bytes match, so
  all implementations accept exactly the same entries.
- Following a key = replicating its entries. Peers compare what they hold with **set reconciliation** (Negentropy)
  and send only the difference. Anyone can relay entries; every entry is checked on arrival. A node remembers the
  IDs of entries it rejected (for example from a revoked device), so it does not fetch them again; it neither relays
  them nor counts them against quotas. Unfollowing cleans the slate: once a feed is no longer replicated (unfollowed,
  untrusted, blocked), its entries go at once, but for the releases the user downloaded or holds a track of, with the
  author's keys and profile they need to stay valid and named. Following again syncs the rest back.
- Logs, cues, tags snapshots and thumbnails travel **with** the entries, so a release's provenance survives as long
  as anyone holds the feed. Covers at full size and scans are fetched on demand from peers serving the release.
- **The DHT only holds pointers** (libp2p Kademlia provider records): who serves a version's audio, who holds a feed,
  who authored records for a TOC, and which nodes are mirrors. It cannot search text. libp2p's default record store
  caps a node at 1,024 keys, so Sazanami plugs in its own SQLite-backed store. Announces are limited to these few kinds
  of keys and to a budget per hour, because each provide is a full DHT lookup and must be repeated before it expires.
  Our own Kademlia implementation may come later; the protocol name (`/szn/kad/1`) lets it replace this one with a
  version bump.
- **Orphan lookups** go: local database first (most records arrive with followed feeds), then connected peers (they
  search the feeds they hold), then mirror nodes, found under one DHT key. Per-track pointers would mean millions of
  DHT keys for a mirror. Records found this way from unknown keys go into a size-capped cache, kept only when the user
  acts on them.
- **Search is local**: SQLite full-text search over the replicated records, with trigram indexing and one
  normalisation (full-width/half-width, hiragana/katakana, wave dash variants) for both index and queries, so
  Japanese works; queries under 3 characters fall back to a substring scan. Romanised and Latin title fields (often
  taken from the scene's folder names) help Latin-script queries. A public search website stays possible but is not
  needed.
- **Growth** is capped by the number of releases that exist: about 35–40 KB per release (a UTF-16 log of 8–17 KB,
  cue, playlist, tags snapshot, record, and a 15 KB thumbnail). Blobs are stored compressed with zstd (logs shrink
  about 6×), so 100k releases come to about 2 GB on disk, about 0.6 GB without thumbnails (a setting).
- **Spam** stays small: only followed and trusted feeds are replicated, each with a quota on entries and blob bytes
  (lower for keys trusted by a curator than for keys the user follows, and together the keys one curator trusts hold
  no more than the curator's own quota, however many there are). The node warns at 80 % of a quota, and the user can
  set an author's limit (any size, twice the current one, or back to the default) when a busy feed they want outgrows
  it. Over its quota an author's other entries wait, but its control entries (devices, revokes, retracts, trusts,
  blocks, profile) still arrive, up to twice the quota: a stolen device key is still revoked on every node that
  replicates the author. Records from unknown keys arrive only when the user looks up a track they own, and are shown
  as unknown.

## Bootstrap and reachability

- Known peers are remembered between restarts.
- A short list of bootstrap addresses ships with the app; it is dialled in parallel with the remembered peers. Finding
  peers through BitTorrent's mainline DHT comes later.
- Publicly reachable nodes act as relays for hole punching, so there is no central relay to take down. A relay
  carries only the introduction (identify, hole punching, DHT); feeds and audio go on direct connections. A feed
  answer with its small files outgrows the 128 KiB a default relay carries per connection, and a relay that carried
  data would carry other people's downloads. Hole punching fails in about 30 % of attempts between NATed peers: the
  feed of a peer nobody can reach directly gets around through the nodes that can (its other followers, mirrors),
  and the app says when a followed key is reachable only through a relay ("Blocked by NAT"). IPv6, UPnP and hole punching make most
  pairs reachable.
- Nodes listen on IPv6 as well as IPv4: many Japanese connections reach the internet natively over IPv6 and share
  IPv4 behind the ISP's NAT.
- A node learns whether it is reachable rather than assuming it: peers on the internet dial back the addresses it is
  seen at, its UPnP mappings and its configured ones (AutoNAT). Two things on a real home network shape this. A
  router maps a port by UPnP even when a firewall on the machine drops what it forwards, so a mapping counts only
  once a peer on the internet reaches it. And a router loops connections to its own public address back into the
  LAN (hairpin NAT), so a peer on the same LAN would reach a public address the internet cannot: only peers on the
  internet test public addresses.
- Measured on a home fibre line with rented boxes in Sweden (public) and Oregon (behind NAT): hole punching between
  the home NAT and the box's NAT worked in under a second whenever the path was open; a download from Oregon ran at
  8 to 9 MB/s direct. Unreachable nodes take one relay reservation within about 20 s of starting.

## Transfer

- Tracks are split into fixed **pieces** of 1 MiB of canonical PCM. A download first fetches the track's hash tree
  (outboard, about 0.4 % of the PCM size) and checks it against `pcm_id`, then fetches pieces from several peers.
- The sender sends a small FLAC stream holding the frames that cover the piece, and says which sample it starts at.
  A FLAC source passes its original frames through without decoding; other sources are decoded and encoded. The
  receiver decodes, cuts the exact piece, and checks it against the hash tree.
- So peers with FLAC -8, FLAC -5, WavPack or TAK share one swarm.
- Senders cannot seek inside a deflated ZIP member (the scene deflates FLACs in ZIPs all the time, for no gain) or in
  an ffmpeg pipe, so the first request for such a track decodes it once into a local FLAC cache (size-capped, least
  recently used first out) and later pieces come from there.
- **Downloaders upload too**: a verified piece is offered to others at once, like BitTorrent. A downloader announces
  the version as soon as its first piece is verified. A new release spreads from one ripper to a hundred downloaders
  without the ripper uploading a hundred copies.
- A peer announces a version when it holds **any** of its tracks; "have" maps say which pieces it can serve, and also
  list other peers serving the version (peer exchange). A downloader looks up every version that contains the tracks
  it wants, so a CD version and a digital version that share tracks share a swarm.
- Peers that send data failing verification are dropped. Slow peers are not: a piece request may take 120 s, and a
  peer whose requests time out is backed off and given fewer at a time; only one that times out three times in a row
  without sending anything is dropped, until the download is resumed. Upload speed limits and upload slots are
  settings; requests per peer are capped.
- Downloads resume after a restart without fetching verified pieces again, check free disk space before starting,
  and can be listed, paused (they stay paused across restarts), resumed and cancelled. The node counts what it
  receives and sends per peer, so the app can show rates, who sends what, and what others fetch from this node.
- A track can be listened to before it is downloaded: a **preview** fetches it from its start, in order, into the
  download store, and the node serves it as a WAV file by byte ranges while it arrives (a library track the same
  way, whatever its format). Previews are small and short-lived: dropped when no one reads them for two minutes,
  and at start.
- Each written file is decoded and checked against its `pcm_id` before a download is reported done.

## Library

- Library folders are added with an explicit choice: shared or not shared. The download folder is a library folder.
  Only folders shared now are served: copies the node made of their tracks (decoded ZIP members, outboards) are
  served only while a shared folder holds them, and are dropped when a folder is un-shared or removed.
- ZIP files are read like folders: audio inside (stored or deflated) is hashed and served without unpacking. Entry
  names without the UTF-8 flag are decoded by detection (CP932 is common); the raw name bytes are kept.
- Decode every supported file, hash the PCM, and check the file's own MD5 when it has one. Cache by (library root,
  relative path, size, mtime), with a quick content probe to recognise moved files, and by "hash of the raw audio
  bytes → `pcm_id`" so a tag edit needs no decode. ZIP members are cached by their central directory entry (name,
  CRC32, sizes), so a cached ZIP is never read again. Device and inode numbers are not used: they change on network
  mounts after every remount, and the owner's library lives on a NAS.
- Image rips: a single file plus a cue (separate or embedded) is split virtually into tracks; each track is
  (file, first frame, frame count).
- Watch library folders for changes, and rescan them periodically, because changes made by other machines on a
  network mount are not reported. Never write to the user's files.
- Rip folders and ZIPs (audio plus log/cue) and store downloads are offered for import: the user signs a record for
  them (signer vs. claimed ripper).
- The node's own data (SQLite, keys, caches) must be on a local disk; the daemon refuses a network file system there,
  because SQLite's locking does not work over it.
- The store database runs in WAL mode with one writer connection, under a lock, and up to four read-only
  connections. A call that only reads takes a read-only connection and never waits for a write: while records arrive
  and the writer commits and checkpoints (an fsync that can take seconds on a busy disk), status, browsing and search
  stay quick.

## Desktop app

- `sazanami` is a native desktop app: Qt 6 with QML and Qt Quick Controls (the Fusion style, with the desktop's
  fonts), from Rust through cxx-qt, linked against the system's Qt. Like the CLI it is a client of the local API
  only and never opens the store, so the two cannot disagree; its requests run off the GUI thread, and long lists are
  Rust list models that fetch a page at a time as the view scrolls and refresh in place by key.
- One window with a menu bar, three tabs (Library, Downloads, Settings), a small player and a status line (peers,
  download and upload rates). The Library is one search over users, releases, tracks and artists, with chips that
  narrow it to one kind, a filter pane (by mark, type, format and years, and whether what trusted users alone bring
  is shown; the marks and that choice are kept across restarts) and pages for a release, an artist and a user, with
  back and forward. The status the app polls names a version of the library (`catalog`): when it changes
  (a record, a follow, a profile, a library folder), the results shown load again. Reviews, downloads, imports and
  text files open in their own windows, no larger than the screen. A folder or ZIP dropped on the window is imported
  and its review opens.
- The review window shows the node's draft of an import (`/api/import/{id}`) and sends each change as it is made, one
  request at a time: a field on Enter or when typing stops, a dropped file at once, tags when typing stops (then it
  reads the draft again, whose fields, track titles and findings follow the tags). Its findings come first, most serious
  first; the personal ones (user names, e-mail addresses) fold into one line ("2 things to check") that Show opens, so
  that problems stay in view. Closing it (Cancel, Escape) signs nothing and leaves the import on the node until the node
  restarts; Discard, shown for a folder or ZIP outside the library folders (a dropped one), makes the node forget it.
  Signing shares first when the share box is ticked; it is ticked by default, except when the folder to add holds other
  files and folders (the box then says how many). While signing would leave the release's folder unshared with whom
  it is signed for (the box unticked), a warning above the box says who cannot download it, in the words of `szn
  import`. Edit has no share box (sharing stays as the owner left it), signs as
  the record's author ("Sign as" locked) and needs a change (a field, a dropped file or a tag, compared with the draft
  as it opened). A file whose tags the node cannot write says why on the Tags tab while "Write tag fixes into my files"
  is on, and its row in the tracks list shows the warning mark even after an edit; the record takes the fix all the
  same. A file found only on signing to take no tags (its ID3v2 tag would lose a frame) is left as it is, and the status
  line says so after "Signed …" (from the files the sign answer's `rewritten` leaves out). A log, cue or playlist of an
  import opens in the text window from the import's `texts`, since an import's files are not stored before signing. In a
  short window the findings box gives up rows (one at least) so that the Release tab still shows its fields and a
  two-line comment.
- It opens the node in the data folder `szn` uses (`--data-dir`, `SZN_DATA_DIR`), with the folder's token. When that
  node's daemon is not running it starts it (`szn` beside the app, from an AppImage a copy of it in the
  data folder, else from `PATH`), and on quit it stops only a daemon it started. With "Keep sharing when the window
  is closed" on (off by default; the first close asks, and the answer becomes the setting), closing the window leaves the node running (the app stays in the tray where there is one) and the
  next start connects to it; Quit stops both. It connects to the local node only, with its token.
- A data folder without a node opens a first-start setup: the identity (new, or from its words or root key file),
  then the profile name and the download folder, someone to follow, the music folder with the share question, and
  the rips found there, each looked up and, if no one has signed it, signed after its import review. Every step
  after the identity can be skipped. An identity restored with a backup shows what came back, then only the steps
  whose content did not (the folders not on this computer listed to pick again). The app makes the node and
  identities by running `szn` (never the store or the keys itself), so the recovery words and the passphrase reach
  only `szn`, through its standard input and environment; the words are shown once, and no log or settings file
  holds them. The root key file is written where the user picks (`~/sazanami-root.key` by default) and is never
  overwritten. The download folder is a node setting, changed through the API, so a node on another machine keeps
  its own.
- The player (the QML singleton `Audio`) is the app's own. It reads a track as a WAV file from the node's
  `/api/play` through the app's connection, so a node on another machine plays the same; a fetching thread keeps
  some seconds of bytes ahead of the decoder, so the output never waits on the network, and a track still arriving
  buffers. symphonia decodes, cpal plays on the system's default output at the track's rate when the output takes
  it (else a windowed-sinc resampler converts), and with no device a null sink takes the samples at real time.
  `preload` decodes the next track right after the current one, so it starts without a gap; when it starts by
  itself `ended` fires and opening it changes nothing. At the end of the last track the player stops at 0 with the
  track kept (`play` plays it again); `stop` forgets the track. The volume slider's gain is its cube.
- The Downloads tab is one table of downloads and uploads, a Rust list model keyed `d:<job>` and `u:<upload>` that
  updates rows in place every second; the filter by state, its counts and the sort are done in the app. Resume is
  offered for a paused download only, Pause for a running one, and Cancel asks first. An upload row has no progress
  bar (size, bytes sent, rate, peers); the node drops it 30 s after its last activity. The details of a download
  (`GET /api/downloads/{id}`) are its facts, its peers, its files and a map of its pieces. The files are listed
  below the release folder they all share; until the download is written, "Saved to" is that folder in the download
  folder. A running download that fetches nothing says why in its state (its `waiting`: "Looking for peers", "No
  peer has the rest", "Peers busy", "Peers not answering"; a group's: "No member online", "No member shares the
  rest"), as does the bar on its release page. That bar is `bytes_done` over `bytes_total`, asked every second, one
  request at a time, an older answer never shown over a newer one.
- The download window sends one `POST /api/get` per release (tracks of several releases make one job each). Its
  example line is the node's `POST /api/name` for the first release picked. Extras are Auto, All, None, or Some with
  a box for each kind of file the release has. "One ZIP, as published" takes the whole release and no template,
  extras or cover (the template is put aside while it is ticked). The text window reads `GET /api/text/{blob}`, fetching the file from peers first (`POST
  /api/files/fetch`) when the node does not hold it.
- Settings has four panes: Library folders, Following and trusts, Identity, and Node and app (and Groups, below). Node
  and app shows every key of `GET /api/settings` and sends each change at once; a key the node lists in `pending` says
  "Takes effect after a restart." beside it. Revoking a device runs `szn device revoke <device> --root-key FILE
  --keep-all` (the device's records stay); a passphrase for the root key goes to `szn` in its environment only. A name
  template the node refuses shows its reason under the field (without the list of placeholders, shown under it already).
  The followed, trusted and blocked lists are read again every 5 s while shown (a key just followed gets its name once
  the node has its profile).
- Private groups sit beside the public network, and a node in none shows nothing of them but File → New Group… and
  Join Group…. Once the node is in a group (or joining one), Settings gets a Groups pane: the groups (with "Waiting
  for the founder" while a join waits), the selected one's members with who is online, its folder, and for the
  founder Invite… (who it is for, then a link to copy, used once, with its end date), the invites made (Cancel) and
  Remove; a member can leave. New Group… makes the group and asks at once who to invite. Everywhere else a group is
  one more source and destination of the one library, marked quietly: a release with a group's record shows the
  group's mark (two people) instead of the class mark, its hover text naming the groups; the filter pane gets a From
  group (Public, then each group: releases with a record of a kind ticked, kept across restarts); Library folders
  has a "Shared with" menu (Everyone and each group, ticked independently, or Nobody) instead of the Shared check
  box, and going public from groups only asks first; the review window signs "for" Everyone or a group, by default
  the group the release's folder is shared with when it is one group, offers to share that folder with the group
  signed for, and asks before signing for everyone from a group-only folder; the release page says "Signed by X for
  <group>", "Shared with …" (for your own record that no folder here shares with whom it is for, a warning under it:
  "Others cannot download this release: …", "Members of <group> cannot download this release: …") and, in
  Versions, who each record is for; a note on a group's record is signed for that
  group ("Note for <group>" in its field); the download window of a group's release shows the group's folder, where
  the node saves it, shared with that group only.
- Light and dark (the system's by default, with a switch), keyboard navigation, HiDPI, from about 800×600 up.

## Security

- Every path from a record (folder names, relative paths, file names, ZIP names) must follow strict path rules, or
  the record is invalid. The rules also cover what Windows and SMB shares cannot store, and names that differ only by
  case. Downloads never write outside the download folder; they write in a private folder with a random name, create
  every file new and never write through a link. The importer maps unsafe names before signing and refuses ZIP
  members with absolute paths or `..`.
- The local API listens on 127.0.0.1 by default, needs the token on every request (no cookie, no login link, no
  web page), checks the Host header (DNS rebinding) and sends no CORS headers, so web pages in the user's browser
  cannot call it. The `szn` command and the app never send the token: each request carries a one-time proof made
  with it, bound to the running daemon, and they take no answer without the daemon's own proof. A program that takes
  the port of a daemon that died learns nothing it can use and cannot answer in the daemon's name; a daemon removes
  the `api.json` such a daemon left when it starts, and `szn identity join` signs only the device key it reads from
  the data folder itself. Other clients may send the token itself in a header. A LAN option exists for headless
  machines such as a NAS. The `szn` command and the app talk to it directly, never through a proxy set in the
  environment.
- Pictures are served only when their bytes are a JPEG or PNG (never SVG). Every answer has a Content-Security-Policy
  that lets nothing load or run, and `nosniff`.
- The `szn` command removes control and direction characters from what it prints to a terminal (peer titles, names,
  notes, paths and logs), so peer text cannot drive the terminal or disguise a name; `--json` and piped output stay
  as the daemon answered.
- The desktop app shows peer data only as plain text: every text element is one of its own components that force
  Qt's plain-text format (Qt's default would render HTML), and a test fails on any QML text element without it. It
  never opens a URL (only a release's own folder, in the file manager), loads QML only from its own resources, gets
  pictures only from `/api/image`, and decodes them in Rust with the JPEG and PNG decoders only and size limits.
- Data from peers is decoded only by pure-Rust code (symphonia for FLAC), in a worker that survives a decoder panic,
  with decoded sizes capped and the stream format checked against the record first. Images from peers are decoded
  with size limits. ffmpeg only ever reads the user's own files, and never WavPack hybrid, DSD or float files, which it
  would decode wrongly without saying so. The files a download writes besides the release's tracks (logs, scans,
  other files, whatever their names) are listed by hash, and the library scan only hashes them: they never reach a
  decoder and never become tracks.
- Only an author's root key can add to its `device` and `revoke` entries: one signed by any other key is refused
  without a trace. A `revoke` of a device the author authorised always gets in, whatever the quotas, so a stolen
  device key can always be stopped.
- A node stores only what it asked a peer for, with what that needs. Entries anyone can sign in an author's name
  (unknown signer, invalid) count in the author's quota within a small budget of their own and are forgotten after a
  week; blobs nothing references are deleted.
- The logs of peer records are checked within limits: each blob once however many files name it, none larger than a
  small blob, a capped number and total size per record, a time budget per run, and a scorer whose time grows with
  the log's size only. A log the checker failed on is not checked again, and a record the daemon died on twice is
  not tried a third time.
- Message sizes and the items of each list in a message are capped, so a message never decodes to much more than
  its size; so are request counts per peer and decoded sizes. A peer gets one whole decode at a time (a track that
  cannot be read in place, an outboard not computed yet, a deflated ZIP member), and a deflated member read by
  ranges is inflated once into a cache. Tags snapshots and the pictures a download embeds are capped, large blobs
  are moved a piece at a time, and a rebuild cut short twice (the node died during it) is not started again.
  Parsers of peer and file data are fuzzed.
- The DHT record store counts an IPv4 address exactly and an IPv6 /64 as one address (a peer reached through a relay
  as the relay's): at most 2 of a key's 20 providers and 10,000 keys per address, and a full key keeps its older
  providers, so peer IDs made up on one machine cannot push out a key's real providers.
- Upload slots go only to requests for audio the node holds, and while they are all taken an address over its share
  gives one up to a waiting address, so peers on one machine cannot keep everyone else waiting.
- A request counts against its peer until its answer is sent: a peer that reads no answers holds at most 32, and
  unsent answers of all peers at most 256 MiB. Connections per peer, inbound connections and streams per connection
  are capped too, so that one peer cannot make a node hold gigabytes.
- Peers listed in `Have` answers are taken within limits (30 an answer, 200 a download, 16 addresses each, no private
  addresses, new contacts 2 a second, dropped after three failed tries), so that one answer cannot turn a downloader
  against another machine or the user's LAN.
- A peer that answers `Have` and then sends nothing is dropped after three timeout rounds, and what timed out goes to
  other peers, so that it cannot hold a download back.

## Privacy and private groups (v2)

- The public network is the default. On it, anyone holding the records can derive the DHT keys and list the IPs
  serving a release, as with BitTorrent. Lookups also tell other nodes which tracks a user holds.
- v2 adds private groups: a set of people who share records and audio among themselves only. There is no
  friend-to-friend mode, and no node ever carries another's data. Exact formats: SPEC §13. (A private group is
  neither an album group nor an identity several people sign for, above.)

### What runs

- One daemon, as before. It runs the public node exactly as today and, for each group the user is in, one more
  network node: the group's node.
- Each group node has its own peer key and its own ports. Members of a group see that group node, not the public
  node, and cannot tell by key that it belongs to the same person as a public node or as another group's node. (They
  do see its IP address, which is the computer's; members know who they share with anyway.)
- A group node uses no DHT, no bootstrap list and no LAN discovery. Groups are small, so members ask each other
  directly: every group node knows the others from the group's signed records of who runs which node, and dials them.
  Nothing about a group is ever put on the public DHT.
- A group node talks only to members. When a peer connects, it must show a certificate: the founder's identity signed
  it for that member's identity key. A peer without a valid, unrevoked certificate gets nothing but the chance to
  show one.
- Hole punching works as on the public network, but only through a reachable member, and only to set up the direct
  connection. Records and audio never go through a relay. So two members who are both unreachable, with no reachable
  member between them, cannot connect.

### Joining and leaving

- Only the founder invites. An invite link is for one person, works once and expires after 7 days. It holds the
  group's ID and name, the founder's identity, the founder's group node's address and a one-time token.
- When the invitee opens it, their node starts a group node and contacts the founder's. If the founder's node is
  online, it signs the newcomer's certificate at once; otherwise the invitee's node keeps trying until it is, or the
  invite expires.
- Removing a member: the founder signs a revocation. It spreads to every member by the group's sync, and each group
  node then drops and refuses the removed member's nodes. The removed member keeps what they have; their records stop
  showing for the others, and come back only if the founder invites them again.
- Members can always pass on what they get. That is accepted; nothing tries to prevent it.

### No shared group secret

An earlier draft had a secret per group that encrypted its records and hid its DHT keys. With the decisions above it
has nothing left to do, so there is none:
- Admission is by certificate. A secret would admit whoever holds it, including someone a member passed it to, and
  removing a member would mean making and handing out a new one.
- Records are only ever sent to admitted members, over connections that are already encrypted (Noise), so there is
  nothing to encrypt with a group key.
- Groups use no DHT, so there are no keys to hide behind a secret.
- The invite needs a one-time token that only the founder's node checks, not a secret everyone holds.

### Signing for a group, or for everyone

- A record signed for everyone is as today: public, synced to followers, announced on the DHT.
- A record signed for a group carries the group's ID inside its signed bytes. The public node refuses it, other
  groups' nodes refuse it, and only that group's members ever receive it. Because the ID is signed, nobody can turn it
  into a public record under the author's name. The same album can have a public record and a group record.
- Group records are releases, notes and retracts. Trust, follows, blocks and profiles stay public only.

### One store, kept apart

- Everything lives in the one store: public entries, and each group's entries marked with their group.
- The public node sees only public entries: it never sends, announces or looks up a group entry, never takes one from
  a peer, and does not serve a picture or log that only group records use.
- A group's node sees only that group's entries (plus the public key entries needed to check signatures), and takes
  nothing else from its peers.
- The library pages mix them: a group record shows like any other, with the groups it is in. The app can filter by
  `public` or by group, next to its existing filters.

### Folders and downloads

- Each library folder is shared publicly, with chosen groups, with both, or with nobody. The public node serves only
  publicly shared folders, as now; a group's node serves only folders shared with its group.
- Each group has its own folder, by default in the download folder under `Groups/<name>`, shared with that group
  only. A download made from a group record runs on the group's node, asks the members only, and lands in that folder.
  It is never announced publicly, and the public node never serves it.

### What a user without groups sees

Nothing changes. No group node runs; the public node, its sync, announces and downloads work as before. The API
answers gain empty `groups` fields.

### Limits

- Members can pass on what they get, and see each other's names and IP addresses.
- The founder's node must be online for someone to join. If the founder loses their identity, the group goes on, but
  nobody can be invited or removed.
- A group node connects to every member: groups are meant for tens of people, not thousands.
- Later: rotating the public node key so announces cannot be linked over time, and lookups that do not reveal the
  exact track.

## Gotchas

- **Gaps**: "append to previous", "leave out" and HTOA give different per-track PCM for the same disc. The standard
  split is at TOC index 01 (what AccurateRip uses); HTOA is track 0 and is not part of the version. Records for other
  splits still work, they are just a different version. Alias hashes for other splits come later.
- **Mixed-mode CDs** (game soundtracks with game data in track 1): the first audio track is track 2, and there is no
  track 0.
- **Wrong offset or another pressing**: different PCM, correctly a different version.
- **Encodings**: EAC logs are UTF-16LE (old ones may be Shift-JIS); cue sheets are often Shift-JIS or lossy ANSI (the
  samples' cues replace Japanese characters and name `.wav` files), so cues give slices at import only and titles come
  from tags; ZIP entry names may be CP932. Detect, keep the original bytes as the blob. CP932 0x8160 decodes to two
  different tildes depending on the decoder, so search folds them together.
- **Titles with `/` and `:`**: rippers' tools replace them differently in file names; Sazanami keeps the original file
  names from the record and maps unsafe characters to their full-width forms only when it must make a name.
- **Hi-res digital**: no TOC, no log; grouped by IDs or curator notes. The 24-bit samples are true 24-bit.
- **TAK/APE/TTA**: decoded through ffmpeg (bit-exact for lossless codecs; the log CRCs prove it). The true bit depth
  comes from ffprobe, not from ffmpeg's output format.

## Stack

- **Rust** for everything.
- **libp2p** (rust-libp2p): Kademlia provider records ("who has X") built in, with our own record store, QUIC + TCP,
  Noise, relay, hole punching (DCUtR), AutoNAT v2, UPnP (IPv4 only), mDNS, request-response. Chosen over iroh because
  iroh has no built-in "who has X" DHT. Our own Kademlia protocol name.
- **negentropy** for set reconciliation of entries, with sessions kept on the responder because request-response is
  one request, one response.
- **blake3** and **bao-tree** for hashes and verified pieces (post-order outboards).
- **symphonia** for FLAC, WAV, AIFF, ALAC; **ffmpeg** subprocess for TAK, APE, WavPack, TTA (local files only).
- **flacenc** for FLAC output (pure Rust, up to 24-bit). FLAC metadata blocks (Vorbis comments, pictures, cue sheet)
  are read and written directly; **lofty** only reads tags from non-FLAC files.
- **zip** for ZIP reading and writing, **image** for thumbnails, **zstd** for blob storage.
- **ed25519-dalek** for signatures, **ciborium** for CBOR (with our own canonical check), **bech32** for key text,
  **age** for the root key passphrase.
- **SQLite** (rusqlite, bundled, FTS5 with trigram) for the library, entries and search.
- **axum** for the daemon's local HTTP API.
- **Qt 6** (QML, Qt Quick Controls) through **cxx-qt** for the desktop app, linked dynamically against the system's
  Qt so that it follows the desktop's fonts, scaling and Wayland or X11.
- **cpal** for the app's audio output (ALSA, which PipeWire serves, WASAPI, CoreAudio), not Qt Multimedia.
- **encoding_rs** and **chardetng** for log, cue and ZIP name encodings.

## Prior art

Soulseek (folder sharing, no content IDs), AccurateRip and CTDB (PCM checksums, no transfer), BitTorrent (pieces,
partial seeding; v2 per-file Merkle roots, but over file bytes), Hypercore and Secure Scuttlebutt (signed feeds),
Nostr (keys as identity, standalone events, Negentropy sync), IPFS (Kademlia provider records).
