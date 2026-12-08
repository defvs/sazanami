//! Signed entries and their bodies (SPEC §5), as plain data.
//!
//! These types hold decoded entries. Encoding them to deterministic CBOR, the strict decoding check, signing, and
//! the validity rules are A3's; a received entry is always kept as its original `entry_bytes`, never re-encoded from
//! these types. Unknown map keys are not represented: they stay in `entry_bytes`.
//!
//! Integer fields use Rust types narrower than CBOR's `uint` where SPEC bounds them; a decoded value that does not fit
//! makes the entry's body invalid (A3 decides how that is reported).

use std::collections::BTreeMap;

use crate::id::{BlobHash, EntryId, PcmId, PublicKey, Signature, TocId, VersionId};
use crate::release::Release;

/// An entry as it travels and is stored: CBOR array `[entry_bytes, sig]` (SPEC §5).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SignedEntry {
    /// The deterministic CBOR of the entry map. Its BLAKE3 hash is the [`EntryId`].
    pub entry_bytes: Vec<u8>,
    /// ed25519 by the entry's `signer` over `"SZE1" || entry_bytes`.
    pub sig: Signature,
}

/// The entry map (SPEC §5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Format version. Only 1 is interpreted; entries with another `v` are stored and relayed.
    pub v: u64,
    /// The root key (the identity).
    pub author: PublicKey,
    /// The root key or a device key.
    pub signer: PublicKey,
    /// The signer's clock, Unix milliseconds (claimed, not trusted).
    pub ts: u64,
    /// The `type` and `body`.
    pub body: EntryBody,
}

/// The entry types of SPEC §5, by their `type` text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryType {
    /// `device`
    Device,
    /// `revoke`
    Revoke,
    /// `profile`
    Profile,
    /// `release`
    Release,
    /// `trust`
    Trust,
    /// `untrust`
    Untrust,
    /// `block`
    Block,
    /// `unblock`
    Unblock,
    /// `note`
    Note,
    /// `retract`
    Retract,
    /// `group`: a private group's charter (SPEC §13).
    Group,
    /// `member`: a member certificate of a group.
    Member,
    /// `unmember`: the revocation of a member certificate.
    Unmember,
    /// `peer`: a member's group node.
    Peer,
}

impl EntryType {
    /// Every known type.
    pub const ALL: [EntryType; 14] = [
        EntryType::Device,
        EntryType::Revoke,
        EntryType::Profile,
        EntryType::Release,
        EntryType::Trust,
        EntryType::Untrust,
        EntryType::Block,
        EntryType::Unblock,
        EntryType::Note,
        EntryType::Retract,
        EntryType::Group,
        EntryType::Member,
        EntryType::Unmember,
        EntryType::Peer,
    ];

    /// The `type` text.
    pub const fn name(self) -> &'static str {
        match self {
            EntryType::Device => "device",
            EntryType::Revoke => "revoke",
            EntryType::Profile => "profile",
            EntryType::Release => "release",
            EntryType::Trust => "trust",
            EntryType::Untrust => "untrust",
            EntryType::Block => "block",
            EntryType::Unblock => "unblock",
            EntryType::Note => "note",
            EntryType::Retract => "retract",
            EntryType::Group => "group",
            EntryType::Member => "member",
            EntryType::Unmember => "unmember",
            EntryType::Peer => "peer",
        }
    }

    /// The type named by `name`, if it is a known one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Whether the root key signs this type (`device`, `revoke`); every other type is signed by a device key.
    pub const fn signed_by_root(self) -> bool {
        matches!(self, EntryType::Device | EntryType::Revoke)
    }

    /// Whether this type exists only in private groups (`group`, `member`, `unmember`, `peer`; SPEC §13).
    pub const fn group_only(self) -> bool {
        matches!(self, EntryType::Group | EntryType::Member | EntryType::Unmember | EntryType::Peer)
    }

    /// Whether an entry of this type may carry a `group` field (SPEC §13): `member`, `unmember`, `peer` must, and
    /// `release`, `note`, `retract` may.
    pub const fn may_carry_group(self) -> bool {
        matches!(
            self,
            EntryType::Member
                | EntryType::Unmember
                | EntryType::Peer
                | EntryType::Release
                | EntryType::Note
                | EntryType::Retract
        )
    }
}

/// An entry's `type` and `body`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryBody {
    /// `device`: authorises a device key.
    Device(Device),
    /// `revoke`: revokes a device key, with keep lists.
    Revoke(Revoke),
    /// `profile`: the identity's public profile.
    Profile(Profile),
    /// `release`: a release record.
    Release(Box<Release>),
    /// `trust`
    Trust(Trust),
    /// `untrust`
    Untrust(KeyTarget),
    /// `block`
    Block(Block),
    /// `unblock`
    Unblock(KeyTarget),
    /// `note`
    Note(Note),
    /// `retract`
    Retract(Retract),
    /// `group`: a private group's charter.
    Group(Charter),
    /// `member`: a member certificate.
    Member(Member),
    /// `unmember`: a member certificate's revocation.
    Unmember(KeyTarget),
    /// `peer`: a member's group node.
    Peer(PeerNode),
    /// Stored and relayed, not interpreted: an unknown `type`, a `v` other than 1, or a `note` with an unknown `kind`
    /// or `target` variant (SPEC §5).
    Uninterpreted {
        /// The entry's `type` text.
        type_name: String,
    },
}

impl EntryBody {
    /// The known type of this body, or `None` for [`EntryBody::Uninterpreted`].
    pub fn entry_type(&self) -> Option<EntryType> {
        Some(match self {
            EntryBody::Device(_) => EntryType::Device,
            EntryBody::Revoke(_) => EntryType::Revoke,
            EntryBody::Profile(_) => EntryType::Profile,
            EntryBody::Release(_) => EntryType::Release,
            EntryBody::Trust(_) => EntryType::Trust,
            EntryBody::Untrust(_) => EntryType::Untrust,
            EntryBody::Block(_) => EntryType::Block,
            EntryBody::Unblock(_) => EntryType::Unblock,
            EntryBody::Note(_) => EntryType::Note,
            EntryBody::Retract(_) => EntryType::Retract,
            EntryBody::Group(_) => EntryType::Group,
            EntryBody::Member(_) => EntryType::Member,
            EntryBody::Unmember(_) => EntryType::Unmember,
            EntryBody::Peer(_) => EntryType::Peer,
            EntryBody::Uninterpreted { .. } => return None,
        })
    }
}

/// `device {key, label?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The device key.
    pub key: PublicKey,
    /// Omitted by default; the UI then shows the device fingerprint.
    pub label: Option<String>,
}

/// `revoke {key, keep?, keep_blob?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revoke {
    /// The revoked device key.
    pub key: PublicKey,
    /// IDs of the device's entries that stay valid. `Some(vec![])` and `None` encode differently.
    pub keep: Option<Vec<EntryId>>,
    /// A blob holding a CBOR array of more entry IDs to keep.
    pub keep_blob: Option<BlobHash>,
}

/// `profile {name, about?, avatar?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Display name.
    pub name: String,
    /// Free text.
    pub about: Option<String>,
    /// A JPEG or PNG of at most 256 KiB.
    pub avatar: Option<BlobHash>,
}

/// `trust {key, note?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trust {
    /// The trusted identity key.
    pub key: PublicKey,
    /// Free text.
    pub note: Option<String>,
}

/// `untrust {key}` and `unblock {key}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyTarget {
    /// The identity key.
    pub key: PublicKey,
}

/// `block {key, reason?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The blocked identity key.
    pub key: PublicKey,
    /// Free text.
    pub reason: Option<String>,
}

/// `retract {entry}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retract {
    /// An entry of the same author whose type is not `device`, `revoke` or `retract`.
    pub entry: EntryId,
}

/// `group {name, nonce}`: a private group's charter (SPEC §13). Its `entry_id` is the group's ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Charter {
    /// The group's name: 1 to 100 bytes, no control characters.
    pub name: String,
    /// Random, so that two groups of one name and founder differ.
    pub nonce: [u8; 16],
}

/// `member {key, name?}`: the founder admits an identity to the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// The member's identity key.
    pub key: PublicKey,
    /// The name the founder gave the invite.
    pub name: Option<String>,
}

/// `peer {peer, addrs?, name?}`: the group node a member's device runs for the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerNode {
    /// The libp2p peer ID, as bytes.
    pub peer: Vec<u8>,
    /// Multiaddrs it listens on, as bytes (at most 16).
    pub addrs: Vec<Vec<u8>>,
    /// The name the member shows in the group.
    pub name: Option<String>,
}

/// `note {target, kind, text?, fields?, other?}`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// What the note is about.
    pub target: NoteTarget,
    /// The kind of note.
    pub kind: NoteKind,
    /// Free text.
    pub text: Option<String>,
    /// For `metadata`: upper-case Vorbis comment names to values; an empty value deletes the key.
    pub fields: Option<BTreeMap<String, String>>,
    /// For `same_release`: the other record or version.
    pub other: Option<NoteTarget>,
}

/// A note target: a map with exactly one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoteTarget {
    /// `{entry}`: a release record (rankings apply to its version).
    Entry(EntryId),
    /// `{version}`
    Version(VersionId),
    /// `{track}`: every version holding that `pcm_id` (ranking only).
    Track(PcmId),
    /// `{toc}`
    Toc(TocId),
}

/// A note kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoteKind {
    /// `preferred`
    Preferred,
    /// `bad_rip`
    BadRip,
    /// `metadata`
    Metadata,
    /// `same_release`
    SameRelease,
    /// `comment`
    Comment,
}

impl NoteKind {
    /// The `kind` text.
    pub const fn name(self) -> &'static str {
        match self {
            NoteKind::Preferred => "preferred",
            NoteKind::BadRip => "bad_rip",
            NoteKind::Metadata => "metadata",
            NoteKind::SameRelease => "same_release",
            NoteKind::Comment => "comment",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names() {
        for t in EntryType::ALL {
            assert_eq!(EntryType::from_name(t.name()), Some(t));
        }
        assert_eq!(EntryType::from_name("Device"), None);
        assert!(EntryType::Revoke.signed_by_root());
        assert!(!EntryType::Retract.signed_by_root());
    }
}
