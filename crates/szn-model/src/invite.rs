//! Invite links of private groups (SPEC §13, Invite links): `sazanami://join/<data>`, `<data>` the unpadded
//! base64url of a deterministic CBOR map.

use std::fmt;

use crate::cbor::{self, Value};
use crate::id::{GroupId, PublicKey};

/// The prefix of an invite link.
pub const JOIN_LINK_PREFIX: &str = "sazanami://join/";
/// The longest invite link, in characters.
pub const MAX_LINK_CHARS: usize = 2048;
/// The most multiaddrs an invite carries.
pub const MAX_INVITE_ADDRS: usize = 8;
/// How long an invite works: 7 days, in milliseconds.
pub const INVITE_LIFETIME_MS: u64 = 7 * 24 * 3600 * 1000;

/// An invite to a private group: everything the invitee's node needs to reach the founder's group node and be
/// admitted once.
#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// The group's ID.
    pub group: GroupId,
    /// The group's name, shown before joining.
    pub name: String,
    /// The founder's identity key.
    pub founder: PublicKey,
    /// The peer ID (its bytes) of the founder's group node.
    pub peer: Vec<u8>,
    /// At most [`MAX_INVITE_ADDRS`] multiaddrs (their bytes) of that node.
    pub addrs: Vec<Vec<u8>>,
    /// Random, used once.
    pub token: [u8; 16],
    /// Unix ms after which the founder's node refuses it.
    pub expires: u64,
}

impl fmt::Debug for Invite {
    /// Leaves the token out: it admits someone.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("group", &self.group)
            .field("name", &self.name)
            .field("founder", &self.founder)
            .field("addrs", &self.addrs.len())
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

/// Why an invite link was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteError(pub String);

impl fmt::Display for InviteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InviteError {}

fn bad<T>(msg: impl Into<String>) -> Result<T, InviteError> {
    Err(InviteError(msg.into()))
}

impl Invite {
    /// The invite map as deterministic CBOR.
    pub fn to_cbor(&self) -> Vec<u8> {
        let items = vec![
            ("v", Value::Uint(1)),
            ("group", Value::Bytes(self.group.0.to_vec())),
            ("name", Value::Text(self.name.clone())),
            ("founder", Value::Bytes(self.founder.0.to_vec())),
            ("peer", Value::Bytes(self.peer.clone())),
            ("addrs", Value::Array(self.addrs.iter().map(|a| Value::Bytes(a.clone())).collect())),
            ("token", Value::Bytes(self.token.to_vec())),
            ("expires", Value::Uint(self.expires)),
        ];
        cbor::encode(&Value::Map(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
    }

    /// Reads an invite map: the strict CBOR check, `v` 1, the fields with their types. Unknown keys are ignored.
    pub fn from_cbor(data: &[u8]) -> Result<Self, InviteError> {
        let v = cbor::decode_strict(data).map_err(|e| InviteError(format!("not an invite: {e}")))?;
        let Value::Map(items) = v else { return bad("not an invite: not a map") };
        let get = |k: &str| items.iter().find(|(key, _)| key == k).map(|(_, v)| v);
        let bytes = |k: &str| match get(k) {
            Some(Value::Bytes(b)) => Ok(b.clone()),
            _ => bad(format!("invite.{k} missing or not bytes")),
        };
        let fixed = |k: &str| -> Result<[u8; 32], InviteError> {
            bytes(k)?.try_into().or_else(|_| bad(format!("invite.{k} is not 32 bytes")))
        };
        match get("v") {
            Some(Value::Uint(1)) => {}
            Some(Value::Uint(n)) => return bad(format!("invite v {n} is not understood")),
            _ => return bad("invite.v missing"),
        }
        let name = match get("name") {
            Some(Value::Text(s)) => s.clone(),
            _ => return bad("invite.name missing or not text"),
        };
        crate::validity::check_group_name("invite.name", &name, false).map_err(InviteError)?;
        let addrs = match get("addrs") {
            Some(Value::Array(a)) if a.len() <= MAX_INVITE_ADDRS => a
                .iter()
                .map(|x| match x {
                    Value::Bytes(b) if !b.is_empty() && b.len() <= crate::validity::MAX_ADDR_BYTES => Ok(b.clone()),
                    _ => bad("invite.addrs holds something other than an address"),
                })
                .collect::<Result<_, _>>()?,
            Some(Value::Array(_)) => return bad(format!("invite.addrs over {MAX_INVITE_ADDRS}")),
            _ => return bad("invite.addrs missing or not an array"),
        };
        let peer = bytes("peer")?;
        if peer.is_empty() || peer.len() > crate::validity::MAX_PEER_ID_BYTES {
            return bad("invite.peer is not a peer ID");
        }
        let token = bytes("token")?.try_into().or_else(|_| bad("invite.token is not 16 bytes"))?;
        let expires = match get("expires") {
            Some(Value::Uint(n)) => *n,
            _ => return bad("invite.expires missing or not an unsigned integer"),
        };
        Ok(Invite {
            group: GroupId(fixed("group")?),
            name,
            founder: PublicKey(fixed("founder")?),
            peer,
            addrs,
            token,
            expires,
        })
    }

    /// `sazanami://join/<data>`.
    pub fn to_link(&self) -> String {
        format!("{JOIN_LINK_PREFIX}{}", base64url(&self.to_cbor()))
    }

    /// Reads an invite link, or its `<data>` alone (surrounding whitespace ignored). Links over
    /// [`MAX_LINK_CHARS`] are refused.
    pub fn parse(text: &str) -> Result<Self, InviteError> {
        let t = text.trim();
        if t.chars().count() > MAX_LINK_CHARS {
            return bad("the invite link is too long");
        }
        let data = t.strip_prefix(JOIN_LINK_PREFIX).unwrap_or(t);
        let bytes = from_base64url(data).ok_or_else(|| InviteError("not an invite link".into()))?;
        Self::from_cbor(&bytes)
    }

    /// The invite's ID as the founder lists it: the first 8 bytes of BLAKE3 of the token, in hex.
    pub fn id(&self) -> String {
        invite_id(&self.token)
    }
}

/// An invite's ID from its token: the first 8 bytes of BLAKE3 of the token, as 16 hex characters.
pub fn invite_id(token: &[u8; 16]) -> String {
    hex::encode(&blake3::hash(token).as_bytes()[..8])
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Unpadded base64url (RFC 4648 §5).
pub fn base64url(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// Reads unpadded base64url; `None` on any other character, on padding, or on a length no encoding gives.
pub fn from_base64url(text: &str) -> Option<Vec<u8>> {
    let vals: Vec<u32> =
        text.bytes().map(|c| ALPHABET.iter().position(|&a| a == c).map(|p| p as u32)).collect::<Option<_>>()?;
    if vals.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, v)| n | (v << (18 - 6 * i)));
        let bytes = chunk.len() - 1;
        // Bits past the last whole byte must be zero (the canonical encoding).
        let spare = 6 * chunk.len() - 8 * bytes;
        if (n >> (24 - 6 * chunk.len())) & ((1 << spare) - 1) != 0 {
            return None;
        }
        for i in 0..bytes {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Invite {
        Invite {
            group: GroupId([7; 32]),
            name: "Friday listening".into(),
            founder: PublicKey([9; 32]),
            peer: vec![0, 36, 8, 1, 18, 32, 1, 2, 3],
            addrs: vec![vec![4, 127, 0, 0, 1, 6, 0x1f, 0x90]],
            token: [5; 16],
            expires: 1_800_000_000_000,
        }
    }

    #[test]
    fn base64url_round_trips() {
        for n in 0..40 {
            let data: Vec<u8> = (0..n).map(|x| (x * 37 + 11) as u8).collect();
            let t = base64url(&data);
            assert!(!t.contains('='));
            assert_eq!(from_base64url(&t), Some(data), "{t}");
        }
        assert_eq!(base64url(b"\xfb\xff"), "-_8");
        assert_eq!(from_base64url("-_8"), Some(b"\xfb\xff".to_vec()));
        assert_eq!(from_base64url("-_9"), None, "spare bits set");
        assert_eq!(from_base64url("abcde"), None);
        assert_eq!(from_base64url("ab=="), None);
        assert_eq!(from_base64url("a+b/"), None);
    }

    #[test]
    fn link_round_trips() {
        let i = sample();
        let link = i.to_link();
        assert!(link.starts_with(JOIN_LINK_PREFIX));
        assert_eq!(Invite::parse(&link), Ok(i.clone()));
        assert_eq!(Invite::parse(&format!("  {}\n", &link[JOIN_LINK_PREFIX.len()..])), Ok(i.clone()));
        assert_eq!(i.id().len(), 16);
        assert!(!format!("{i:?}").contains("token"));
    }

    #[test]
    fn bad_links_are_refused() {
        let i = sample();
        assert!(Invite::parse("sazanami://join/").is_err());
        assert!(Invite::parse("sazanami://join/@@@").is_err());
        let mut long = i.clone();
        long.addrs = vec![vec![1; 200]; 8];
        assert!(Invite::parse(&long.to_link()).is_err(), "over 2,048 characters");
        let mut many = i.clone();
        many.addrs = vec![vec![1]; 9];
        assert!(Invite::parse(&many.to_link()).unwrap_err().0.contains("over 8"));
        let mut empty = i.clone();
        empty.name = String::new();
        assert!(Invite::parse(&empty.to_link()).is_err());
        // v 2 is refused; unknown keys are ignored.
        let Value::Map(mut items) = cbor::decode_strict(&i.to_cbor()).unwrap() else { unreachable!() };
        items.push(("zz".into(), Value::Uint(1)));
        assert_eq!(Invite::parse(&base64url(&cbor::encode(&Value::Map(items.clone())))), Ok(i.clone()));
        for (k, val) in items.iter_mut() {
            if k == "v" {
                *val = Value::Uint(2);
            }
        }
        assert!(Invite::parse(&base64url(&cbor::encode(&Value::Map(items)))).unwrap_err().0.contains("v 2"));
    }
}
