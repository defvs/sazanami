//! Messages of the peer protocols (SPEC §9) and their CBOR codec.
//!
//! Every message is a CBOR map with one key, the message's name in snake_case, whose value is the map of its fields,
//! or a bare text string for a message without fields: `{"reconcile": {"session": 7, "authors": [h'…'], "msg":
//! h'…'}}`, `"busy"`. Byte fields are byte strings, IDs and keys 32-byte byte strings, peer IDs and multiaddrs their
//! binary forms, and an entry is the array `[entry_bytes, sig]` of SPEC §5, passed through unchanged. Optional fields
//! are left out when absent. Decoders ignore unknown fields and refuse unknown messages, oversize messages, trailing
//! bytes and lists over their caps ([`LIST_MAX`] items, [`SHORT_LIST_MAX`] for `types`, `peers` and `addrs`), so that
//! a message never decodes to much more than its size.
//!
//! | Protocol | Request | Response |
//! |---|---|---|
//! | `/szn/feed/1` | `reconcile {session, authors, msg}`, `get {ids}` | `reconcile {session, msg}`, `entries {entries, key_entries, blobs}` |
//! | `/szn/recs/1` | `find {pcm_ids? \| toc_ids?, authors_first?, cursor?}` | `found {entries, key_entries, blobs, cursor?}` |
//! | `/szn/have/1` | `have {version?, pcm_ids, blobs?}` | `have {tracks, blobs, peers}` |
//! | `/szn/audio/1` | `outboard {id, offset, len}`, `piece_audio {pcm_id, k}`, `piece_blob {hash, k}` | `outboard {size, data}`, `piece_audio {first_frame, flac}`, `piece_blob {data}` |
//! | `/szn/blob/1` | `get {hash}` | `blob {data}` |
//! | `/szn/group/1` | `join {group, token, entries}`, `admit {group, entries}` | `joined {entries}`, `admitted {fresh}`, `refused {reason, entries}` |
//!
//! Every response may instead be `"busy"` (the peer's inbound, upload or feed session limits are full: try later),
//! `"not_found"` where something is looked up, or `{"refused": <reason>}`.

use std::fmt;
use std::io;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use libp2p::StreamProtocol;
use serde::de::{self, DeserializeOwned, IgnoredAny, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use szn_model::{Signature, SignedEntry};

use crate::limits::{AUDIO_RESPONSE_MAX, LIST_MAX, REQUEST_MAX, RESPONSE_MAX, SHORT_LIST_MAX};

/// `/szn/feed/1`.
pub const FEED: StreamProtocol = StreamProtocol::new("/szn/feed/1");
/// `/szn/recs/1`.
pub const RECS: StreamProtocol = StreamProtocol::new("/szn/recs/1");
/// `/szn/have/1`.
pub const HAVE: StreamProtocol = StreamProtocol::new("/szn/have/1");
/// `/szn/audio/1`.
pub const AUDIO: StreamProtocol = StreamProtocol::new("/szn/audio/1");
/// `/szn/blob/1`.
pub const BLOB: StreamProtocol = StreamProtocol::new("/szn/blob/1");
/// `/szn/group/1`: joining a private group and being admitted by its members' group nodes (SPEC §13).
pub const GROUP: StreamProtocol = StreamProtocol::new("/szn/group/1");

/// A byte string. Decoded segment by segment, never preallocated from a length the peer claims.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct Bytes(pub Vec<u8>);

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bytes({} bytes)", self.0.len())
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(v: Vec<u8>) -> Self {
        Self(v)
    }
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

struct BytesVisitor;

impl Visitor<'_> for BytesVisitor {
    type Value = Vec<u8>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a byte string")
    }

    fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Vec<u8>, E> {
        Ok(v.to_vec())
    }

    fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> Result<Vec<u8>, E> {
        Ok(v)
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_byte_buf(BytesVisitor).map(Self)
    }
}

/// A byte string of exactly `N` bytes: IDs, keys, hashes and signatures.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fixed<const N: usize>(pub [u8; N]);

/// A 32-byte ID, key or hash.
pub type H32 = Fixed<32>;

impl<const N: usize> fmt::Debug for Fixed<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in &self.0[..N.min(8)] {
            write!(f, "{b:02x}")?;
        }
        f.write_str("…")
    }
}

impl<const N: usize> Serialize for Fixed<N> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

impl<'de, const N: usize> Deserialize<'de> for Fixed<N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = d.deserialize_byte_buf(BytesVisitor)?;
        let len = v.len();
        v.try_into().map(Self).map_err(|_| de::Error::invalid_length(len, &"a fixed-size byte string"))
    }
}

/// An entry on the wire: the CBOR array `[entry_bytes, sig]` (SPEC §5), carried exactly as received.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WireEntry(pub SignedEntry);

impl Serialize for WireEntry {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut t = s.serialize_tuple(2)?;
        t.serialize_element(&Bytes(self.0.entry_bytes.clone()))?;
        t.serialize_element(&Fixed(self.0.sig.0))?;
        t.end()
    }
}

impl<'de> Deserialize<'de> for WireEntry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = WireEntry;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an array [entry_bytes, sig]")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<WireEntry, A::Error> {
                let bytes: Bytes = seq.next_element()?.ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let sig: Fixed<64> = seq.next_element()?.ok_or_else(|| de::Error::invalid_length(1, &self))?;
                if seq.next_element::<IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(3, &self));
                }
                Ok(WireEntry(SignedEntry { entry_bytes: bytes.0, sig: Signature(sig.0) }))
            }
        }
        d.deserialize_tuple(2, V)
    }
}

/// Decodes a list of at most `N` items (SPEC §9 Limits). A longer list is refused while it is read, before more than
/// `N` items are held, and nothing is reserved from the length the peer claims.
fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(d: D) -> Result<Vec<T>, D::Error> {
    d.deserialize_seq(ListVisitor::<T, N>(PhantomData))
}

/// [`list`] for an optional field.
fn opt_list<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(d: D) -> Result<Option<Vec<T>>, D::Error> {
    struct Listed<T, const N: usize>(Vec<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Listed<T, N> {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            list::<_, _, N>(d).map(Listed)
        }
    }
    Ok(Option::<Listed<T, N>>::deserialize(d)?.map(|l| l.0))
}

struct ListVisitor<T, const N: usize>(PhantomData<T>);

impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for ListVisitor<T, N> {
    type Value = Vec<T>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "a list of at most {N} items")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        if let Some(n) = seq.size_hint()
            && n > N
        {
            return Err(de::Error::invalid_length(n, &self));
        }
        let mut out = Vec::new();
        while out.len() < N {
            match seq.next_element()? {
                Some(x) => out.push(x),
                None => return Ok(out),
            }
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(de::Error::invalid_length(N + 1, &self));
        }
        Ok(out)
    }
}

/// Why a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// A field is malformed or out of range.
    BadRequest,
    /// The feed responder already keeps 8 sessions for this peer.
    SessionLimit,
    /// More than 1,000 authors in a feed session.
    AuthorsLimit,
    /// A Negentropy message over `frame_size_limit`.
    FrameLimit,
    /// The responder failed to answer (its stores failed).
    Internal,
    /// A reason this node does not know.
    #[serde(other)]
    Other,
}

/// `/szn/feed/1` requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedRequest {
    /// One Negentropy message of a session (the first one opens it). A session's authors are those of its last
    /// message; a message with other authors starts the session over.
    Reconcile {
        /// Chosen by the initiator, per peer.
        session: u64,
        /// The authors whose entries are reconciled, at most 1,000.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        authors: Vec<H32>,
        /// The Negentropy message, at most `frame_size_limit` bytes.
        msg: Bytes,
        /// A typed session: only the authors' entries of these `type`s are reconciled (at most 16, each at most 64
        /// bytes). Absent: every entry.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "opt_list::<_, _, SHORT_LIST_MAX>"
        )]
        types: Option<Vec<String>>,
    },
    /// The entries with these IDs.
    Get {
        /// Entry IDs, at most 1,000.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        ids: Vec<H32>,
    },
}

/// `/szn/feed/1` responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedResponse {
    /// The responder's Negentropy message.
    Reconcile {
        /// The request's session.
        session: u64,
        /// The Negentropy message.
        msg: Bytes,
    },
    /// The held entries among those asked for (possibly fewer, to fit the response limit), the `device` and `revoke`
    /// entries they need, and the small blobs they reference.
    Entries {
        /// Entries asked for.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        entries: Vec<WireEntry>,
        /// Key entries they need.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        key_entries: Vec<WireEntry>,
        /// Small blobs (at most 1 MiB each), raw bytes.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        blobs: Vec<Bytes>,
    },
    /// Try later.
    Busy,
    /// Refused.
    Refused(Refusal),
}

/// `/szn/recs/1` requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecsRequest {
    /// Entries of any author that mention these tracks or TOCs; exactly one of `pcm_ids` and `toc_ids`.
    Find {
        /// Tracks.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "opt_list::<_, _, LIST_MAX>")]
        pcm_ids: Option<Vec<H32>>,
        /// TOCs.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "opt_list::<_, _, LIST_MAX>")]
        toc_ids: Option<Vec<H32>>,
        /// Entries by these authors first.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "opt_list::<_, _, LIST_MAX>")]
        authors_first: Option<Vec<H32>>,
        /// The previous page's cursor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<Bytes>,
    },
}

/// `/szn/recs/1` responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecsResponse {
    /// At most 200 entries, with the key entries and small blobs they need.
    Found {
        /// Entries found.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        entries: Vec<WireEntry>,
        /// Key entries they need.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        key_entries: Vec<WireEntry>,
        /// Small blobs, raw bytes.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        blobs: Vec<Bytes>,
        /// Present when more results follow.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<Bytes>,
    },
    /// Try later.
    Busy,
    /// Refused.
    Refused(Refusal),
}

/// `/szn/have/1` requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HaveRequest {
    /// What the peer can serve of these tracks and blobs.
    Have {
        /// The version asked about, for the list of other peers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<H32>,
        /// Tracks.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        pcm_ids: Vec<H32>,
        /// Blobs.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "opt_list::<_, _, LIST_MAX>")]
        blobs: Option<Vec<H32>>,
    },
}

/// What a peer can serve of one track.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireHolding {
    /// Nothing.
    None,
    /// Every piece.
    Complete,
    /// Bit `k % 8` of byte `k / 8` is piece `k`.
    Partial {
        /// Number of pieces of the track.
        pieces: u32,
        /// `ceil(pieces / 8)` bytes.
        bits: Bytes,
    },
}

/// Another peer serving a version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WirePeer {
    /// Peer ID (binary).
    pub id: Bytes,
    /// Multiaddrs (binary).
    #[serde(deserialize_with = "list::<_, _, SHORT_LIST_MAX>")]
    pub addrs: Vec<Bytes>,
}

/// `/szn/have/1` responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HaveResponse {
    /// One holding per requested track, one flag per requested blob, and up to 30 other peers serving the version.
    Have {
        /// Per track, in request order.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        tracks: Vec<WireHolding>,
        /// Per blob, in request order.
        #[serde(deserialize_with = "list::<_, _, LIST_MAX>")]
        blobs: Vec<bool>,
        /// Other peers known to serve the version (empty without `version`).
        #[serde(deserialize_with = "list::<_, _, SHORT_LIST_MAX>")]
        peers: Vec<WirePeer>,
    },
    /// Try later.
    Busy,
    /// Refused.
    Refused(Refusal),
}

/// `/szn/audio/1` requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioRequest {
    /// Bytes `[offset, offset + len)` of the outboard of a track (`pcm_id`) or blob.
    Outboard {
        /// `pcm_id` or blob hash.
        id: H32,
        /// Byte offset in the outboard.
        offset: u64,
        /// At most 4 MiB.
        len: u32,
    },
    /// Piece `k` of a track as FLAC.
    PieceAudio {
        /// The track.
        pcm_id: H32,
        /// Piece index.
        k: u32,
    },
    /// Piece `k` of a blob, raw.
    PieceBlob {
        /// The blob.
        hash: H32,
        /// Piece index.
        k: u32,
    },
}

/// `/szn/audio/1` responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioResponse {
    /// The length of `S` or of the blob, and the outboard bytes asked for (shorter at its end).
    Outboard {
        /// Length of the data.
        size: u64,
        /// Outboard bytes.
        data: Bytes,
    },
    /// A FLAC stream whose first decoded frame is track frame `first_frame` (SPEC §9 bounds).
    PieceAudio {
        /// First frame.
        first_frame: u64,
        /// The FLAC stream.
        flac: Bytes,
    },
    /// The raw bytes of a blob piece.
    PieceBlob {
        /// Piece bytes.
        data: Bytes,
    },
    /// The peer has no such track, blob or piece.
    NotFound,
    /// Try later.
    Busy,
    /// Refused.
    Refused(Refusal),
}

/// `/szn/blob/1` requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobRequest {
    /// A whole blob of at most 1 MiB.
    Get {
        /// The blob.
        hash: H32,
    },
}

/// `/szn/blob/1` responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobResponse {
    /// The blob's bytes.
    Blob {
        /// Bytes.
        data: Bytes,
    },
    /// Not held, or over 1 MiB.
    NotFound,
    /// Try later.
    Busy,
    /// Refused.
    Refused(Refusal),
}

/// How many entries a `/szn/group/1` message carries at most.
pub const GROUP_ENTRIES_MAX: usize = 256;

/// `/szn/group/1` requests (SPEC §13, Group nodes). They run only on direct connections, and are the only peer
/// protocol a group node offers a peer it has not admitted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupRequest {
    /// Joins the group with an invite: sent to the founder's group node.
    Join {
        /// The group's ID.
        group: H32,
        /// The invite's token.
        token: Fixed<16>,
        /// The joiner's `peer` entry and its identity's `device` and `revoke` entries.
        #[serde(deserialize_with = "list::<_, _, GROUP_ENTRIES_MAX>")]
        entries: Vec<WireEntry>,
    },
    /// Presents the sender's credentials: its certificate and `peer` entry, the charter, the founder's `peer` entries
    /// and the `device` and `revoke` entries they need.
    Admit {
        /// The group's ID.
        group: H32,
        /// The entries.
        #[serde(deserialize_with = "list::<_, _, GROUP_ENTRIES_MAX>")]
        entries: Vec<WireEntry>,
    },
}

/// `/szn/group/1` responses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupResponse {
    /// Joined: the charter, the new certificate, the founder's `peer` entries, and the founder's `device` and `revoke`
    /// entries.
    Joined {
        /// The entries.
        #[serde(deserialize_with = "list::<_, _, GROUP_ENTRIES_MAX>")]
        entries: Vec<WireEntry>,
    },
    /// Admitted. `fresh`: the connection was opened before the peer was admitted, and runs no group protocol; the
    /// dialer opens a new one.
    Admitted {
        /// Open a new connection.
        fresh: bool,
    },
    /// Refused.
    Refused {
        /// Why.
        reason: GroupRefusal,
        /// For `removed`, the `unmember` entry (with the `device` and `revoke` entries it needs).
        #[serde(default, deserialize_with = "list::<_, _, GROUP_ENTRIES_MAX>")]
        entries: Vec<WireEntry>,
    },
    /// Try later.
    Busy,
}

/// Why a `/szn/group/1` request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupRefusal {
    /// The invite's token is not known.
    Unknown,
    /// The invite was used.
    Used,
    /// The invite expired.
    Expired,
    /// The founder cancelled the invite.
    Cancelled,
    /// A `join` sent to a node that is not the founder's.
    NotFounder,
    /// The sender's identity holds no certificate.
    NotMember,
    /// The sender's identity was removed from the group.
    Removed,
    /// The node is not in that group.
    WrongGroup,
    /// The entries do not check out.
    BadEntries,
    /// A reason this node does not know.
    #[serde(other)]
    Other,
}

impl GroupRefusal {
    /// The reason's name, as on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Used => "used",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::NotFounder => "not_founder",
            Self::NotMember => "not_member",
            Self::Removed => "removed",
            Self::WrongGroup => "wrong_group",
            Self::BadEntries => "bad_entries",
            Self::Other => "other",
        }
    }
}

/// A request or response message of one protocol.
pub trait Message: Serialize + DeserializeOwned + Send + 'static {}

impl<T: Serialize + DeserializeOwned + Send + 'static> Message for T {}

/// Encodes a message.
pub fn encode<M: Serialize>(m: &M) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(m, &mut out).expect("CBOR encoding into a Vec does not fail");
    out
}

/// Decodes a whole message: no trailing bytes.
pub fn decode<M: DeserializeOwned>(mut bytes: &[u8]) -> io::Result<M> {
    let m = ciborium::de::from_reader(&mut bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if !bytes.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes after the message"));
    }
    Ok(m)
}

/// Reads one whole message of at most `max` bytes (the stream's end ends it).
pub async fn read_limited<T: AsyncRead + Unpin + Send>(io: &mut T, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    io.take(max + 1).read_to_end(&mut buf).await?;
    if buf.len() as u64 > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("message over {max} bytes")));
    }
    Ok(buf)
}

/// The request-response codec of one protocol: CBOR messages, read up to the protocol's limits (SPEC §9). Writes are
/// not checked: responders size their responses, and requests come from this crate.
pub struct Codec<Req, Resp> {
    response_max: u64,
    refused: Option<Arc<AtomicU64>>,
    _types: PhantomData<fn() -> (Req, Resp)>,
}

impl<Req, Resp> Clone for Codec<Req, Resp> {
    fn clone(&self) -> Self {
        Self { response_max: self.response_max, refused: self.refused.clone(), _types: PhantomData }
    }
}

impl<Req, Resp> Codec<Req, Resp> {
    /// A codec with the response limit of `protocol`: 4 MiB of data plus framing for `/szn/audio/1`, 1 MiB for
    /// `/szn/group/1`, 10 MiB for the others.
    pub fn for_protocol(protocol: &StreamProtocol) -> Self {
        let response_max = if *protocol == AUDIO {
            AUDIO_RESPONSE_MAX
        } else if *protocol == GROUP {
            REQUEST_MAX
        } else {
            RESPONSE_MAX
        };
        Self { response_max, refused: None, _types: PhantomData }
    }

    /// Counts the requests refused while reading (over 1 MiB or undecodable) in `counter`. libp2p resets the stream
    /// and reports no event for them.
    pub fn counting_refused(mut self, counter: Arc<AtomicU64>) -> Self {
        self.refused = Some(counter);
        self
    }
}

impl<Req: Message, Resp: Message> libp2p::request_response::Codec for Codec<Req, Resp> {
    type Protocol = StreamProtocol;
    type Request = Req;
    type Response = Resp;

    async fn read_request<T: AsyncRead + Unpin + Send>(&mut self, _: &StreamProtocol, io: &mut T) -> io::Result<Req> {
        let r = read_limited(io, REQUEST_MAX).await.and_then(|b| decode(&b));
        if r.is_err()
            && let Some(c) = &self.refused
        {
            c.fetch_add(1, Ordering::Relaxed);
        }
        r
    }

    async fn read_response<T: AsyncRead + Unpin + Send>(&mut self, _: &StreamProtocol, io: &mut T) -> io::Result<Resp> {
        decode(&read_limited(io, self.response_max).await?)
    }

    async fn write_request<T: AsyncWrite + Unpin + Send>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
        req: Req,
    ) -> io::Result<()> {
        io.write_all(&encode(&req)).await?;
        io.close().await
    }

    async fn write_response<T: AsyncWrite + Unpin + Send>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
        res: Resp,
    ) -> io::Result<()> {
        io.write_all(&encode(&res)).await?;
        io.close().await
    }
}

/// The encoded size of an entry on the wire, for sizing responses.
pub fn entry_wire_len(e: &SignedEntry) -> u64 {
    // Array header, byte string header (at most 9) and bytes, 64-byte signature with its 2-byte header.
    1 + 9 + e.entry_bytes.len() as u64 + 66
}

/// The encoded size of a blob in a bundle.
pub fn blob_wire_len(len: usize) -> u64 {
    9 + len as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::request_response::Codec as _;

    #[test]
    fn entries_vectors() {
        let v = szn_vectors::load("entries.json");
        let entries = szn_vectors::array(&v["entries"]);
        assert_eq!(entries.len(), 14);
        for e in entries {
            let signed = SignedEntry {
                entry_bytes: szn_vectors::bytes(&e["entry_bytes"]),
                sig: Signature(szn_vectors::bytes(&e["sig"]).try_into().unwrap()),
            };
            let wire = szn_vectors::bytes(&e["wire"]);
            let ours = encode(&WireEntry(signed.clone()));
            assert_eq!(ours, wire, "{}", szn_vectors::text(&e["name"]));
            assert!(entry_wire_len(&signed) >= ours.len() as u64);
            assert_eq!(decode::<WireEntry>(&wire).unwrap().0, signed);
            // Inside a response, entries keep their bytes.
            let resp =
                FeedResponse::Entries { entries: vec![WireEntry(signed.clone())], key_entries: vec![], blobs: vec![] };
            let enc = encode(&resp);
            assert!(enc.windows(wire.len()).any(|w| w == wire.as_slice()));
            assert_eq!(decode::<FeedResponse>(&enc).unwrap(), resp);
        }
    }

    #[test]
    fn shapes() {
        // Unit variants are bare strings, others single-key maps; optional fields are left out.
        assert_eq!(encode(&FeedResponse::Busy), encode(&"busy"));
        let find =
            RecsRequest::Find { pcm_ids: Some(vec![Fixed([1; 32])]), toc_ids: None, authors_first: None, cursor: None };
        let value: ciborium::Value = ciborium::de::from_reader(encode(&find).as_slice()).unwrap();
        let map = value.as_map().unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map[0].0.as_text(), Some("find"));
        assert_eq!(map[0].1.as_map().unwrap().len(), 1);
        assert_eq!(
            encode(&AudioResponse::Refused(Refusal::BadRequest)),
            encode(&std::collections::BTreeMap::from([("refused", "bad_request")]))
        );
        // A refusal this node does not know still decodes.
        let unknown = encode(&std::collections::BTreeMap::from([("refused", "new_reason")]));
        assert_eq!(decode::<BlobResponse>(&unknown).unwrap(), BlobResponse::Refused(Refusal::Other));
        // A reconcile message: `types` only in a typed session.
        let fields = |m: &FeedRequest| -> Vec<String> {
            let value: ciborium::Value = ciborium::de::from_reader(encode(m).as_slice()).unwrap();
            let inner = value.as_map().unwrap()[0].1.as_map().unwrap().clone();
            let mut keys: Vec<String> = inner.iter().map(|(k, _)| k.as_text().unwrap().to_owned()).collect();
            keys.sort();
            keys
        };
        let plain =
            FeedRequest::Reconcile { session: 1, authors: vec![Fixed([2; 32])], msg: Bytes(vec![0x61]), types: None };
        assert_eq!(fields(&plain), ["authors", "msg", "session"]);
        let typed = FeedRequest::Reconcile {
            session: 1,
            authors: vec![Fixed([2; 32])],
            msg: Bytes(vec![0x61]),
            types: Some(vec!["revoke".into(), "retract".into()]),
        };
        assert_eq!(fields(&typed), ["authors", "msg", "session", "types"]);
        assert_eq!(decode::<FeedRequest>(&encode(&typed)).unwrap(), typed);
    }

    #[test]
    fn decoder_rejects() {
        let get = FeedRequest::Get { ids: vec![Fixed([7; 32])] };
        let mut enc = encode(&get);
        assert_eq!(decode::<FeedRequest>(&enc).unwrap(), get);
        // Trailing bytes.
        enc.push(0);
        assert!(decode::<FeedRequest>(&enc).is_err());
        // Wrong ID length.
        let bad = encode(&std::collections::BTreeMap::from([(
            "get",
            std::collections::BTreeMap::from([("ids", vec![Bytes(vec![7; 31])])]),
        )]));
        assert!(decode::<FeedRequest>(&bad).is_err());
        // Unknown message.
        assert!(decode::<FeedRequest>(&encode(&"close")).is_err());
        // An array where a byte string belongs.
        let arr = encode(&std::collections::BTreeMap::from([(
            "get",
            std::collections::BTreeMap::from([("ids", vec![vec![7u8; 32]])]),
        )]));
        assert!(decode::<FeedRequest>(&arr).is_err());
        // Unknown fields are ignored.
        let extra = encode(&std::collections::BTreeMap::from([(
            "piece_audio",
            std::collections::BTreeMap::from([
                ("pcm_id", ciborium::Value::Bytes(vec![3; 32])),
                ("k", ciborium::Value::Integer(5.into())),
                ("later", ciborium::Value::Text("x".into())),
            ]),
        )]));
        assert_eq!(decode::<AudioRequest>(&extra).unwrap(), AudioRequest::PieceAudio { pcm_id: Fixed([3; 32]), k: 5 });
        // A byte string claiming far more bytes than the message has fails without allocating them.
        assert!(
            decode::<BlobResponse>(&[
                0xa1, 0x64, b'b', b'l', b'o', b'b', 0xa1, 0x64, b'd', b'a', b't', b'a', 0x5b, 0x7f, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0xff
            ])
            .is_err()
        );
        // Entries with a third element or a short signature.
        assert!(decode::<WireEntry>(&encode(&(Bytes(vec![1]), Bytes(vec![0; 64]), 1u8))).is_err());
        assert!(decode::<WireEntry>(&encode(&(Bytes(vec![1]), Bytes(vec![0; 63])))).is_err());
    }

    fn block_on<F: Future>(f: F) -> F::Output {
        futures::executor::block_on(f)
    }

    #[test]
    fn codec_limits() {
        let mut feed: Codec<FeedRequest, FeedResponse> = Codec::for_protocol(&FEED);
        let mut audio: Codec<AudioRequest, AudioResponse> = Codec::for_protocol(&AUDIO);
        // A request of just over 1 MiB is refused; one just under passes.
        let ids = |n| FeedRequest::Get { ids: vec![Fixed([9; 32]); n] };
        let msg = |n| FeedRequest::Reconcile { session: 1, authors: vec![], msg: Bytes(vec![7; n]), types: None };
        let under = encode(&msg((1 << 20) - 64));
        let over = encode(&msg(1 << 20));
        assert!(under.len() as u64 <= REQUEST_MAX && over.len() as u64 > REQUEST_MAX);
        assert!(block_on(feed.read_request(&FEED, &mut futures::io::Cursor::new(under))).is_ok());
        assert!(block_on(feed.read_request(&FEED, &mut futures::io::Cursor::new(over))).is_err());
        // Audio responses: 4 MiB of data fits with its framing; one byte more of data does not.
        let piece = |n: usize| AudioResponse::PieceAudio { first_frame: u64::MAX, flac: Bytes(vec![0; n]) };
        let full = encode(&piece(4 << 20));
        assert!(block_on(audio.read_response(&AUDIO, &mut futures::io::Cursor::new(full))).is_ok());
        let more = encode(&piece((4 << 20) + 256));
        assert!(block_on(audio.read_response(&AUDIO, &mut futures::io::Cursor::new(more))).is_err());
        // Other responses: 10 MiB.
        let blobs =
            |n: usize| FeedResponse::Entries { entries: vec![], key_entries: vec![], blobs: vec![Bytes(vec![0; n])] };
        assert!(
            block_on(feed.read_response(&FEED, &mut futures::io::Cursor::new(encode(&blobs((10 << 20) - 64))))).is_ok()
        );
        assert!(block_on(feed.read_response(&FEED, &mut futures::io::Cursor::new(encode(&blobs(10 << 20))))).is_err());
        // Writing and reading back.
        let mut out = futures::io::Cursor::new(Vec::new());
        block_on(feed.write_request(&FEED, &mut out, ids(3))).unwrap();
        assert_eq!(
            block_on(feed.read_request(&FEED, &mut futures::io::Cursor::new(out.into_inner()))).unwrap(),
            ids(3)
        );
    }

    /// Security review M9: every list of every message is capped while it is decoded. A list at its cap decodes; one
    /// item more, or a length claimed over the cap, makes the message undecodable before the items are held.
    #[test]
    fn lists_are_capped() {
        fn at_cap<M: Message + PartialEq + std::fmt::Debug>(what: &str, cap: usize, make: impl Fn(usize) -> M) {
            let full = make(cap);
            assert_eq!(decode::<M>(&encode(&full)).unwrap(), full, "{what}: {cap} items");
            let err = decode::<M>(&encode(&make(cap + 1))).unwrap_err();
            assert!(err.to_string().contains(&format!("at most {cap} items")), "{what}: {err}");
        }
        let id = |i: usize| Fixed(*blake3::hash(&(i as u64).to_le_bytes()).as_bytes());
        let ids = |n: usize| (0..n).map(id).collect::<Vec<H32>>();
        let entry = |i: usize| WireEntry(SignedEntry { entry_bytes: vec![i as u8], sig: Signature([1; 64]) });
        let entries = |n: usize| (0..n).map(entry).collect::<Vec<_>>();
        let blobs = |n: usize| (0..n).map(|i| Bytes(vec![i as u8])).collect::<Vec<_>>();
        let reconcile = |authors, types| FeedRequest::Reconcile { session: 1, authors, msg: Bytes(vec![]), types };
        at_cap("reconcile authors", LIST_MAX, |n| reconcile(ids(n), None));
        at_cap("reconcile types", SHORT_LIST_MAX, |n| reconcile(vec![], Some(vec!["release".to_string(); n])));
        at_cap("get ids", LIST_MAX, |n| FeedRequest::Get { ids: ids(n) });
        let found = |e, k, b| FeedResponse::Entries { entries: e, key_entries: k, blobs: b };
        at_cap("entries", LIST_MAX, |n| found(entries(n), vec![], vec![]));
        at_cap("key entries", LIST_MAX, |n| found(vec![], entries(n), vec![]));
        at_cap("blobs", LIST_MAX, |n| found(vec![], vec![], blobs(n)));
        let find = |p, t, a| RecsRequest::Find { pcm_ids: p, toc_ids: t, authors_first: a, cursor: None };
        at_cap("find pcm_ids", LIST_MAX, |n| find(Some(ids(n)), None, None));
        at_cap("find toc_ids", LIST_MAX, |n| find(None, Some(ids(n)), None));
        at_cap("find authors_first", LIST_MAX, |n| find(Some(ids(1)), None, Some(ids(n))));
        let page = |e, k, b| RecsResponse::Found { entries: e, key_entries: k, blobs: b, cursor: None };
        at_cap("found entries", LIST_MAX, |n| page(entries(n), vec![], vec![]));
        at_cap("found key entries", LIST_MAX, |n| page(vec![], entries(n), vec![]));
        at_cap("found blobs", LIST_MAX, |n| page(vec![], vec![], blobs(n)));
        let have = |p, b| HaveRequest::Have { version: None, pcm_ids: p, blobs: b };
        at_cap("have pcm_ids", LIST_MAX, |n| have(ids(n), None));
        at_cap("have blobs", LIST_MAX, |n| have(vec![], Some(ids(n))));
        let held = |t, b, p| HaveResponse::Have { tracks: t, blobs: b, peers: p };
        at_cap("held tracks", LIST_MAX, |n| held(vec![WireHolding::None; n], vec![], vec![]));
        at_cap("held blobs", LIST_MAX, |n| held(vec![], vec![true; n], vec![]));
        let peer = |addrs| WirePeer { id: Bytes(vec![1; 38]), addrs };
        at_cap("peers", SHORT_LIST_MAX, |n| held(vec![], vec![], vec![peer(vec![]); n]));
        at_cap("addrs", SHORT_LIST_MAX, |n| held(vec![], vec![], vec![peer(blobs(n))]));

        // A list of unknown length is cut once past its cap, before the rest is read.
        let mut get = encode(&FeedRequest::Get { ids: vec![] });
        assert_eq!(get.pop(), Some(0x80));
        get.push(0x9f);
        for i in 0..LIST_MAX + 1 {
            get.extend(encode(&id(i)));
        }
        get.push(0xff);
        assert!(decode::<FeedRequest>(&get).is_err());
        get.truncate(get.len() - 1 - 34);
        get.push(0xff);
        assert!(decode::<FeedRequest>(&get).is_ok());
        // An optional list may be left out or null.
        assert_eq!(decode::<RecsRequest>(&encode(&find(None, None, None))).unwrap(), find(None, None, None));
        let null = encode(&std::collections::BTreeMap::from([(
            "find",
            std::collections::BTreeMap::from([("pcm_ids", ciborium::Value::Null)]),
        )]));
        assert_eq!(decode::<RecsRequest>(&null).unwrap(), find(None, None, None));
    }
}
