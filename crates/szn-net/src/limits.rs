//! The fixed values of SPEC §8 and §9. They are not settings.

use std::time::Duration;

/// 1 MiB.
pub const MIB: u64 = 1 << 20;

/// Largest request message, every protocol (§9).
pub const REQUEST_MAX: u64 = MIB;
/// Largest response message, every protocol but `/szn/audio/1` (§9).
pub const RESPONSE_MAX: u64 = 10 * MIB;
/// Largest `flac` or `data` field of a `PieceAudio`, `PieceBlob` or `Outboard` response, and largest `len` of an
/// `Outboard` request (§9).
pub const AUDIO_DATA_MAX: u64 = 4 * MIB;
/// What the CBOR framing of an `/szn/audio/1` response may add to its 4 MiB of data: the variant name, the field
/// names, `size`/`first_frame` and the byte string header.
pub const AUDIO_FRAMING: u64 = 256;
/// Largest `/szn/audio/1` response message.
pub const AUDIO_RESPONSE_MAX: u64 = AUDIO_DATA_MAX + AUDIO_FRAMING;
/// Largest blob sent whole by `/szn/blob/1` `Get` or with a feed bundle (§9).
pub const SMALL_BLOB_MAX: u64 = MIB;

/// Request timeout of `/szn/audio/1` (§9).
pub const AUDIO_TIMEOUT: Duration = Duration::from_secs(120);
/// Request timeout of every other protocol (§9).
pub const OTHER_TIMEOUT: Duration = Duration::from_secs(30);

/// Requests in flight to one peer, per protocol (§9).
pub const OUTBOUND_PER_PEER_PER_PROTOCOL: usize = 4;
/// Inbound requests served at once per peer, all protocols together; more are answered `busy` (§9).
pub const INBOUND_PER_PEER: usize = 8;

/// Negentropy `frame_size_limit` of `/szn/feed/1` (§9).
pub const FRAME_SIZE_LIMIT: u64 = 60_000;
/// Authors per feed session (§9).
pub const AUTHORS_PER_SESSION: usize = 1_000;
/// `types` of a typed feed session, and the length of each (§9).
pub const TYPES_PER_SESSION: usize = 16;
/// Longest `type` in a typed feed session, bytes (§9).
pub const TYPE_NAME_MAX: usize = 64;
/// Feed sessions a responder keeps per peer (§9).
pub const SESSIONS_PER_PEER: usize = 8;
/// A feed session ends this long after its last message (§9).
pub const SESSION_TTL: Duration = Duration::from_secs(60);
/// Feed sessions a responder keeps, all peers together; more are answered `busy` (§9). A peer holds about 3 at
/// a time (one per kind of session, each for a minute after its last message, every 5 minutes).
pub const FEED_SESSIONS_MAX: usize = 1_024;
/// Bytes of the sets a responder's feed sessions hold, all together (40 bytes an entry); a session whose set would
/// pass it is answered `busy` (§9).
pub const FEED_SETS_MAX_BYTES: u64 = 256 * MIB;
/// Reconcile rounds an initiator runs in one feed session (§9). A fresh sync of 200,000 entries takes 108, of
/// 1,000,000 entries 536; two sets of 200,000 with nothing in common, 262.
pub const SYNC_ROUNDS_MAX: u32 = 10_000;
/// Entry IDs to fetch an initiator learns in one feed session before it stops reconciling and fetches them (§9):
/// twice a followed author's default quota.
pub const SYNC_NEED_MAX: usize = 400_000;
/// How long an initiator's feed session runs before it stops with what it has stored (§9).
pub const SYNC_SESSION_MAX: Duration = Duration::from_secs(10 * 60);
/// Most items in a list of a message: IDs, entries, key entries, blobs, holdings (§9). Far above what is sent there:
/// 1,000 authors per feed session and IDs per `Get`, 200 entries per `Find` page, the tracks and files of one release
/// (a record holds at most about 7,900 32-byte hashes). A longer list makes the message undecodable; an answer stops
/// before it.
pub const LIST_MAX: usize = 10_000;
/// Most items in a short list: a session's `types` (16 allowed), a `Have` response's `peers` (30 sent) and each
/// peer's `addrs` (16 sent) (§9).
pub const SHORT_LIST_MAX: usize = 64;

/// Entries per `Find` response (§9).
pub const FIND_PAGE: u32 = 200;
/// `device` and `revoke` entries of one author a receiver takes from one `Get` or `Find` answer (§9): the cap of §6
/// on what a node takes from an author with a quota.
pub const KEY_ENTRIES_PER_ANSWER: usize = 1_000;
/// Other peers in a `Have` response (§9).
pub const HAVE_PEERS: usize = 30;

/// Piece size (§4).
pub const PIECE: u64 = MIB;
/// How far a `PieceAudio` stream may start before `f0` and end after `f1`, in frames (§9).
pub const PIECE_FRAME_SLACK: u64 = 65_535;

/// Kademlia protocol name (§8).
pub const KAD_PROTOCOL: &str = "/szn/kad/1";
/// Provider record lifetime (§8).
pub const PROVIDER_TTL: Duration = Duration::from_secs(48 * 3600);
/// Republish interval of the node's own provider records (§8).
pub const REPUBLISH: Duration = Duration::from_secs(22 * 3600);
/// Providers stored per key (§8).
pub const PROVIDERS_PER_KEY: usize = 20;
/// A full key's provider with the oldest refresh is replaced when its refresh is older than this (§8).
pub const PROVIDER_STALE: Duration = Duration::from_secs(24 * 3600);
/// Keys stored per remote peer ID (§8).
pub const KEYS_PER_PEER: u64 = 2_000;
/// Keys stored per remote IP address (§8).
pub const KEYS_PER_IP: u64 = 10_000;
/// Default disk budget of the provider record store (§8, a setting).
pub const DEFAULT_RECORD_BUDGET: u64 = 1_000_000_000;
/// Default announce budget, provides per hour (§8, a setting).
pub const DEFAULT_ANNOUNCE_PER_HOUR: u32 = 300;

/// Default upload slots: peers served audio at once (§9, a setting).
pub const DEFAULT_UPLOAD_SLOTS: usize = 8;

/// Free space a download needs: `2 × estimate + 1 GiB` (§10).
pub const FREE_SPACE_MARGIN: u64 = 1 << 30;
