//! Storage traits the network layer works against (SPEC §5, §8, §9).
//!
//! `szn-store` implements them on SQLite (A3), `szn-audio` the outboard cache of library tracks (A1), and `szn-net`
//! (A4) calls them to answer and make peer requests. The `test-util` feature has in-memory implementations
//! ([`crate::mem`]) so that A4 can test without the other crates.
//!
//! Calls block: async callers use `tokio::task::spawn_blocking`. Implementations are shared between threads and use
//! interior mutability.

use crate::entry::SignedEntry;
use crate::error::Result;
use crate::id::{BlobHash, ContentId, EntryId, PcmId, PublicKey, TocId, VersionId};

/// What a node knows of an entry ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryState {
    /// Never seen: a sync may fetch it.
    Unknown,
    /// Stored (valid, pending or uninterpreted).
    Held,
    /// Recorded as invalid (the entry itself may be deleted): never fetched again (SPEC §5).
    Invalid,
}

/// One item of the Negentropy reconciliation set of `/szn/feed/1` (SPEC §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SyncItem {
    /// The entry's `ts`.
    pub ts: u64,
    /// The entry's ID.
    pub id: EntryId,
}

/// Why a stored entry is not interpreted yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PendingReason {
    /// `ts` is more than 10 minutes ahead of the local clock (SPEC §5 Clocks).
    FromTheFuture,
    /// The signer's device was revoked with a keep-list blob the node does not hold yet.
    WaitingForKeepList(BlobHash),
    /// Signed by a device key with no `device` entry known yet.
    UnknownDevice,
}

/// Why an entry was refused without being stored. The peer that sent it is dropped for the session (SPEC §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RejectReason {
    /// The signature does not verify, or a `device` or `revoke` entry is signed by a key other than its author's
    /// root key (rule 3; only the author's own signature counts for those).
    Signature,
    /// The bytes fail the strict CBOR check, or are not an entry map.
    Encoding,
    /// Over 256 KiB.
    TooLarge,
    /// A group entry offered to the public node, or to the node of another group; or a public entry (other than a
    /// `device` or `revoke` entry) offered to a group's node (SPEC §13, validity 1).
    Scope,
}

/// The result of [`EntryStore::insert`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InsertOutcome {
    /// New and stored.
    Stored,
    /// New, stored, and not interpreted until the reason clears.
    Pending(PendingReason),
    /// Already held or already recorded as invalid; nothing changed.
    Known,
    /// Passed the signature and encoding checks but broke a validity rule: its ID is recorded as invalid.
    Invalid(String),
    /// Not stored.
    Rejected(RejectReason),
}

/// Entries to send in one response, with what they need (SPEC §5, §9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntryBundle {
    /// The entries asked for or found.
    pub entries: Vec<SignedEntry>,
    /// Every `device` and `revoke` entry of the authors of `entries` that were signed by a device key, once each.
    pub key_entries: Vec<SignedEntry>,
    /// The small blobs the entries and key entries reference that travel with them: `log`, `cue`, `playlist`,
    /// `tags`, `thumb`, keep lists and avatars, each at most 1 MiB. Their bytes come from the [`BlobStore`].
    pub blobs: Vec<BlobHash>,
}

/// What a `Find` looks for (SPEC §9 `/szn/recs/1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindKeys {
    /// Entries that mention any of these tracks.
    Tracks(Vec<PcmId>),
    /// Entries that mention any of these TOCs.
    Tocs(Vec<TocId>),
}

/// A `Find` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindQuery {
    /// What to look for.
    pub keys: FindKeys,
    /// Entries by these authors come first, then the responder's own trusted authors, then others.
    pub authors_first: Vec<PublicKey>,
    /// The cursor of the previous page, as the store returned it.
    pub cursor: Option<Vec<u8>>,
    /// At most this many entries (the protocol's limit is 200).
    pub limit: u32,
}

/// One page of `Find` results.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindPage {
    /// The entries found, with the key entries and blobs they need.
    pub bundle: EntryBundle,
    /// Opaque; present when more results follow.
    pub cursor: Option<Vec<u8>>,
}

/// The entries a node holds (SPEC §5), as the network layer sees them.
pub trait EntryStore: Send + Sync {
    /// The state of one entry ID.
    fn state(&self, id: &EntryId) -> Result<EntryState>;

    /// One held entry.
    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>>;

    /// Checks and stores one entry received from a peer or made locally. Checks run in SPEC §5 order (size,
    /// encoding, signature, validity). Several entries of one response go in with `device` and `revoke` entries
    /// first.
    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome>;

    /// [`EntryStore::insert`] for an entry received with `blob_bytes` bytes of small blobs it references that the
    /// node lacks, stored after it if it is stored (SPEC §9): a store with feed quotas counts them (SPEC §6). The
    /// default ignores them.
    fn insert_with_blobs(&self, entry: &SignedEntry, blob_bytes: u64) -> Result<InsertOutcome> {
        let _ = blob_bytes;
        self.insert(entry)
    }

    /// The reconciliation set for these authors (SPEC §9): every held entry by them that passed the signature and
    /// encoding checks, except those invalid by revocation, waiting for a keep-list blob, or not yet valid by the
    /// clock rule. Entries signed by a device key with no known `device` entry are left out too: they cannot be
    /// checked yet.
    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>>;

    /// The reconciliation set of a typed session (SPEC §9): the items of [`EntryStore::sync_items`] whose entry's
    /// `type` is one of `types`. The default reads each entry back; stores with an index on the type override it.
    fn sync_items_typed(&self, authors: &[PublicKey], types: &[String]) -> Result<Vec<SyncItem>> {
        let mut out = Vec::new();
        for item in self.sync_items(authors)? {
            let Some(e) = self.get(&item.id)? else { continue };
            if crate::codec::decode_envelope(&e.entry_bytes).is_ok_and(|env| types.contains(&env.type_name)) {
                out.push(item);
            }
        }
        Ok(out)
    }

    /// The held entries among `ids`, with their key entries and small blobs (a `Get` response).
    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle>;

    /// A number that changes whenever the store does (an entry stored, removed or changing state; other changes may
    /// move it too), if the store keeps one. A responder shares a reconciliation set with a new session only while it
    /// is unchanged (SPEC §9); without it, each session has a set of its own.
    fn generation(&self) -> Option<u64> {
        None
    }

    /// Entries of any author that mention the query's tracks or TOCs (a `Find` response).
    fn find(&self, query: &FindQuery) -> Result<FindPage>;
}

/// Blobs a node holds (SPEC §4): stored copies, or files in the library.
pub trait BlobStore: Send + Sync {
    /// The blob's size, if held.
    fn size(&self, hash: &BlobHash) -> Result<Option<u64>>;

    /// The whole blob, if held. Callers use it for blobs of at most 1 MiB; larger ones go by [`BlobStore::read`].
    fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>>;

    /// Bytes `[offset, offset + len)` of the blob (shorter at its end), if held. Piece `k` is offset `k·2^20`, length
    /// `2^20`.
    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> Result<Option<Vec<u8>>>;

    /// Stores a blob and returns its hash.
    fn put(&self, data: &[u8]) -> Result<BlobHash>;

    /// Stores the blob `hash` of `size` bytes given piece by piece: `piece(k)` returns bytes `[k·2^20, (k+1)·2^20)`
    /// (shorter at its end). Fails, storing nothing, when they are not `size` bytes hashing to `hash`. By default the
    /// pieces are joined and given to [`BlobStore::put`]; a store that keeps large blobs takes them a piece at a time,
    /// never whole in memory.
    fn put_pieces(&self, hash: &BlobHash, size: u64, piece: &mut dyn FnMut(u64) -> Result<Vec<u8>>) -> Result<()> {
        let mut data = Vec::new();
        for k in 0..size.div_ceil(1 << 20) {
            data.extend_from_slice(&piece(k)?);
        }
        if data.len() as u64 != size || crate::codec::blob_hash(&data) != *hash {
            return Err(crate::Error::Io(std::io::Error::other("the pieces are not the blob")));
        }
        self.put(&data)?;
        Ok(())
    }

    /// Whether serving a piece of the blob now reads it whole first (a deflated ZIP member not unpacked yet): such
    /// requests run one at a time per asking peer (SPEC §9). By default, never.
    fn needs_decode(&self, hash: &BlobHash) -> Result<bool> {
        let _ = hash;
        Ok(false)
    }
}

/// A `size` and a slice of an outboard (an `Outboard` response, SPEC §9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboardSlice {
    /// The length of `S` or of the blob.
    pub size: u64,
    /// Bytes `[offset, offset + len)` of the outboard (shorter at its end).
    pub data: Vec<u8>,
}

/// Post-order outboards (SPEC §4) of tracks and blobs.
///
/// For library tracks the outboard is computed from `S` on first use and cached (A1); for downloads it is the
/// verified outboard received from a peer (A4).
pub trait OutboardStore: Send + Sync {
    /// A slice of the outboard of a track (`pcm_id`) or blob, if this node has or can make it.
    fn outboard(&self, id: &ContentId, offset: u64, len: u32) -> Result<Option<OutboardSlice>>;

    /// Stores a whole outboard whose root the caller has checked against `id` and `size`.
    fn put_outboard(&self, id: &ContentId, size: u64, outboard: &[u8]) -> Result<()>;

    /// Whether giving the outboard now takes reading the whole track or blob (it is not computed yet): such requests
    /// run one at a time per asking peer (SPEC §9). By default, never.
    fn needs_decode(&self, id: &ContentId) -> Result<bool> {
        let _ = id;
        Ok(false)
    }
}

/// Class of a `szn/v1/feed` announce, for the announce budget (SPEC §8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FeedClass {
    /// The node's own identity.
    Own,
    /// A key the user follows.
    Followed,
    /// Any other feed the node holds.
    Other,
}

/// One DHT provider record a node wants to announce (SPEC §8). The DHT key is `BLAKE3(namespace || id)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Announce {
    /// `szn/v1/mirror`, in mirror mode.
    Mirror,
    /// `szn/v1/feed` for an author whose feed the node holds.
    Feed {
        /// The author.
        author: PublicKey,
        /// For the budget order.
        class: FeedClass,
    },
    /// `szn/v1/toc` for the TOC of one of the user's own records.
    Toc(TocId),
    /// `szn/v1/version` for a version the node holds a verified piece of.
    Version {
        /// The version.
        id: VersionId,
        /// Last time the user or a peer used it (Unix ms), for the budget order.
        last_used_ms: u64,
    },
}

/// The provider records the node should announce now (the store knows the library, downloads, trust and mirror
/// setting; the network layer applies the budget and timing).
pub trait AnnounceSource: Send + Sync {
    /// Everything to announce, in any order.
    fn announces(&self) -> Result<Vec<Announce>>;
}
