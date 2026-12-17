//! Shared types and traits of Sazanami: IDs, keys, entries and record types (SPEC §1, §5), audio facts and pieces
//! (§2–§4), and the storage traits the network layer works against (§8, §9).
//!
//! Phase A0 defines the types and trait signatures. A3 adds here the entry encoding with the strict CBOR check,
//! signing, bech32m key text, the validity rules, and the path rules and name mapping (§10).

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]
#![warn(missing_docs)]

pub mod audio;
pub mod cbor;
pub mod codec;
#[cfg(any(test, feature = "test-util"))]
pub mod conformance;
pub mod draft;
pub mod entry;
pub mod error;
pub mod hashes;
pub mod id;
pub mod invite;
pub mod keys;
#[cfg(any(test, feature = "test-util"))]
pub mod mem;
pub mod paths;
pub mod phrase;
pub mod refs;
pub mod release;
pub mod search;
pub mod store;
pub mod validity;

pub use audio::{
    AccurateRip, AudioAnalyzer, AudioProbe, CdTrackPosition, CdValues, EmbeddedChecksum, FileAnalysis, FileRef,
    PcmFormat, PieceAudio, PieceBitmap, PieceDecoder, PieceSource, TrackAudioFacts, TrackHolding, TrackShape,
    TrackSlice,
};
pub use codec::{DecodeError, Envelope, decode_entry, decode_envelope, entry_id};
pub use draft::{BlobSource, DraftBlob, DraftTrack, FindingKind, ReleaseDraft, ReviewFinding, Severity, TextSpan};
pub use entry::{
    Block, Charter, Device, Entry, EntryBody, EntryType, KeyTarget, Member, Note, NoteKind, NoteTarget, PeerNode,
    Profile, Retract, Revoke, SignedEntry, Trust,
};
pub use error::{Error, Result};
pub use hashes::{toc_id, version_id, version_id_of};
pub use id::{
    BlobHash, ContentId, EntryId, GroupId, HexPrefix, KeyRole, PcmId, PublicKey, Signature, TocId, VersionId,
};
pub use invite::{Invite, InviteError};
pub use keys::{KeyTextError, SecretKey, fingerprint, follow_link, key_from_text, key_to_text, parse_follow, verify};
pub use paths::{PathCollision, PathRule, check_collisions, check_component, check_path, map_name};
pub use release::{
    CdDisc, Container, Digital, Disc, DiscLayout, FileRole, OrigFile, Picture, Release, ReleaseFile, ReleaseIds,
    ReleaseKind, TAGS_SNAPSHOT_ITEMS, TAGS_SNAPSHOT_MAX, TagsFile, TagsSnapshot, TocEntry, Track,
};
pub use store::{
    Announce, AnnounceSource, BlobStore, EntryBundle, EntryState, EntryStore, FeedClass, FindKeys, FindPage, FindQuery,
    InsertOutcome, OutboardSlice, OutboardStore, PendingReason, RejectReason, SyncItem,
};
