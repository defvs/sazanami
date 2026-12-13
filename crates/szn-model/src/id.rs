//! Hash IDs, keys and signatures (SPEC §1).
//!
//! Every hash ID is 32 bytes and prints as 64 lowercase hex characters. Parsing accepts either case. The CLI also
//! accepts a prefix of 8 or more hex characters ([`HexPrefix`]); resolving it to a unique ID is the store's job.

use std::fmt;
use std::str::FromStr;

use crate::error::{Error, Result};

fn parse_hash(s: &str) -> Result<[u8; 32]> {
    if s.len() != 64 {
        return Err(Error::Hex(format!("expected 64 hex characters, got {}", s.len())));
    }
    let mut out = [0u8; 32];
    hex::decode_to_slice(s, &mut out).map_err(|e| Error::Hex(e.to_string()))?;
    Ok(out)
}

macro_rules! hash_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub [u8; 32]);

        impl $name {
            /// The raw 32 bytes.
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            /// Lowercase hex, 64 characters.
            pub fn to_hex(&self) -> String {
                hex::encode(self.0)
            }
        }

        impl From<[u8; 32]> for $name {
            fn from(b: [u8; 32]) -> Self {
                Self(b)
            }
        }

        impl AsRef<[u8]> for $name {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.to_hex())
            }
        }

        impl FromStr for $name {
            type Err = Error;

            /// Parses exactly 64 hex characters (either case).
            fn from_str(s: &str) -> Result<Self> {
                parse_hash(s).map(Self)
            }
        }
    };
}

hash_id!(
    /// `BLAKE3(S)`: the ID of a track's audio (SPEC §2).
    PcmId
);
hash_id!(
    /// `BLAKE3("SZV1" || track count || pcm_ids)`: the ID of a set of tracks in order (SPEC §4).
    VersionId
);
hash_id!(
    /// `BLAKE3("SZT1" || ...)` over a CD's TOC (SPEC §3).
    TocId
);
hash_id!(
    /// `BLAKE3(entry_bytes)`: the ID of a signed entry (SPEC §5).
    EntryId
);
hash_id!(
    /// BLAKE3 of a blob's bytes: logs, cues, playlists, pictures, scans, tags snapshots, thumbnails, keep lists
    /// (SPEC §4).
    BlobHash
);
hash_id!(
    /// A `pcm_id` or a blob hash, where the wire does not say which: the `id` of an `Outboard` request (SPEC §9).
    ContentId
);
hash_id!(
    /// A private group's ID: the `entry_id` of its charter (SPEC §13).
    GroupId
);

impl From<PcmId> for ContentId {
    fn from(id: PcmId) -> Self {
        Self(id.0)
    }
}

impl From<BlobHash> for ContentId {
    fn from(id: BlobHash) -> Self {
        Self(id.0)
    }
}

/// A prefix of 8 to 64 hex characters naming an ID on the command line (SPEC §1).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct HexPrefix {
    /// The prefix as lowercase hex.
    hex: String,
}

impl HexPrefix {
    /// The shortest prefix the CLI accepts.
    pub const MIN_LEN: usize = 8;

    /// The prefix as lowercase hex.
    pub fn as_str(&self) -> &str {
        &self.hex
    }

    /// Whether `id` starts with this prefix.
    pub fn matches(&self, id: &[u8; 32]) -> bool {
        hex::encode(id).starts_with(&self.hex)
    }

    /// The lowest and highest 32-byte values with this prefix, inclusive, for a range query over sorted IDs.
    pub fn bounds(&self) -> ([u8; 32], [u8; 32]) {
        let lo = format!("{:0<64}", self.hex);
        let hi = format!("{:f<64}", self.hex);
        (parse_hash(&lo).expect("valid hex"), parse_hash(&hi).expect("valid hex"))
    }
}

impl FromStr for HexPrefix {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        if !(Self::MIN_LEN..=64).contains(&s.len()) {
            return Err(Error::Hex(format!("a prefix has 8 to 64 hex characters, got {}", s.len())));
        }
        if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Hex(format!("not hex: {s:?}")));
        }
        Ok(Self { hex: s.to_ascii_lowercase() })
    }
}

impl fmt::Display for HexPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex)
    }
}

impl fmt::Debug for HexPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HexPrefix({})", self.hex)
    }
}

/// An ed25519 public key as its 32 bytes (RFC 8032 encoding), not checked to be a valid curve point.
///
/// The same bytes are an identity (root) key or a device key depending on where they appear; the text form
/// (bech32m, SPEC §1) depends on that role, so there is no `Display`. Key text encoding and decoding, fingerprints
/// and signing are A3's (`szn-model`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    /// The raw 32 bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for PublicKey {
    fn from(b: [u8; 32]) -> Self {
        Self(b)
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({})", hex::encode(self.0))
    }
}

/// The role of a key, which picks the bech32m HRP of its text form (SPEC §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyRole {
    /// The root key, the identity: HRP `szn`.
    Identity,
    /// A device key: HRP `szd`.
    Device,
}

impl KeyRole {
    /// The bech32m human-readable part.
    pub const fn hrp(self) -> &'static str {
        match self {
            KeyRole::Identity => "szn",
            KeyRole::Device => "szd",
        }
    }
}

/// An ed25519 signature (64 bytes), over `"SZE1" || entry_bytes` for entries (SPEC §5).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Signature(pub [u8; 64]);

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signature({})", hex::encode(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_hex_round_trip() {
        let s = "532554fa49f59f815f02e2d61d08a0390eafbef90931ea7ad0ab327d12cb1678";
        let id: PcmId = s.parse().unwrap();
        assert_eq!(id.to_string(), s);
        assert_eq!(s.to_uppercase().parse::<PcmId>().unwrap(), id);
        assert!(s[..63].parse::<PcmId>().is_err());
        assert!(format!("{s}0").parse::<PcmId>().is_err());
        assert!(s.replace('5', "g").parse::<PcmId>().is_err());
        assert_eq!(format!("{id:?}"), format!("PcmId({s})"));
    }

    #[test]
    fn prefix() {
        let id: EntryId = "ee548922e30aab776e8b60d1a46ea0ac85f42dd74b3d3488acce73500ed504bd".parse().unwrap();
        let p: HexPrefix = "EE548922e".parse().unwrap();
        assert!(p.matches(id.as_bytes()));
        assert!(!"ee548923".parse::<HexPrefix>().unwrap().matches(id.as_bytes()));
        let (lo, hi) = p.bounds();
        assert!(lo <= id.0 && id.0 <= hi);
        assert_eq!(lo[..4], [0xee, 0x54, 0x89, 0x22]);
        assert_eq!(lo[4], 0xe0);
        assert_eq!(hi[4], 0xef);
        assert_eq!(hi[31], 0xff);
        assert!("ee54892".parse::<HexPrefix>().is_err());
        assert!("ee54892x".parse::<HexPrefix>().is_err());
        assert!("e".repeat(65).parse::<HexPrefix>().is_err());
    }
}
