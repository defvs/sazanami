//! Key text (bech32m, SPEC §1), fingerprints, follow links, secret keys and entry signatures (SPEC §5).
//!
//! The bech32m code is written from BIP-350; `szn-vectors`' cross-check compares the vectors with the `bech32`
//! crate, and the key text fuzz target compares this decoder with it.

use std::fmt;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};

use crate::entry::SignedEntry;
use crate::error::{Error, Result};
use crate::id::{KeyRole, PublicKey, Signature};

const CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BECH32_CONST: u32 = 1;
const BECH32M_CONST: u32 = 0x2bc8_30a3;

/// Length of a key's text: HRP (3), `1`, 52 data characters, 6 checksum characters.
pub const KEY_TEXT_LEN: usize = 62;
/// Characters in a fingerprint (80 bits).
pub const FINGERPRINT_LEN: usize = 16;

fn polymod(values: impl IntoIterator<Item = u8>) -> u32 {
    const GEN: [u32; 5] = [0x3b6a_57b2, 0x2650_8e6d, 0x1ea1_19fa, 0x3d42_33dd, 0x2a14_62b3];
    let mut chk: u32 = 1;
    for v in values {
        let b = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ v as u32;
        for (i, g) in GEN.iter().enumerate() {
            if (b >> i) & 1 == 1 {
                chk ^= g;
            }
        }
    }
    chk
}

fn hrp_expand(hrp: &[u8]) -> impl Iterator<Item = u8> + '_ {
    hrp.iter().map(|c| c >> 5).chain([0]).chain(hrp.iter().map(|c| c & 31))
}

/// 8-bit bytes to 5-bit groups, zero-padded.
fn to_groups(data: &[u8]) -> Vec<u8> {
    let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for &b in data {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(((acc >> bits) & 31) as u8);
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(((acc << (5 - bits)) & 31) as u8);
    }
    out
}

/// 5-bit groups to bytes; `None` when the padding is 5 bits or more, or not zero.
fn from_groups(groups: &[u8]) -> Option<Vec<u8>> {
    let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for &g in groups {
        acc = (acc << 5) | g as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
        acc &= (1 << bits) - 1;
    }
    (bits < 5 && acc == 0).then_some(out)
}

/// The text of a key in the role's HRP: `szn1…` for an identity, `szd1…` for a device (62 characters, lowercase).
pub fn key_to_text(key: &PublicKey, role: KeyRole) -> String {
    let hrp = role.hrp().as_bytes();
    let groups = to_groups(key.as_bytes());
    let pm = polymod(hrp_expand(hrp).chain(groups.iter().copied()).chain([0; 6])) ^ BECH32M_CONST;
    let checksum = (0..6).map(|i| ((pm >> (5 * (5 - i))) & 31) as u8);
    let mut s = String::with_capacity(KEY_TEXT_LEN);
    s.push_str(role.hrp());
    s.push('1');
    s.extend(groups.into_iter().chain(checksum).map(|g| CHARSET[g as usize] as char));
    s
}

/// Why key text is refused (SPEC §1). [`KeyTextError::reason`] gives the reason names of `keys.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyTextError {
    /// Upper- and lower-case letters mixed (a key in all upper case is accepted).
    MixedCase,
    /// No `1` separating the HRP from the data.
    NoSeparator,
    /// A data character outside the bech32 charset, or fewer than 6 data characters.
    BadCharacter,
    /// The checksum is neither bech32m nor bech32.
    BadChecksum,
    /// A valid bech32 (BIP-173) checksum where bech32m is required.
    Bech32Checksum,
    /// The HRP is not the expected role's.
    WrongHrp,
    /// The padding bits are not zero, or there are 5 or more of them.
    NonzeroPadding,
    /// The data is not 32 bytes.
    WrongLength,
}

impl KeyTextError {
    /// The reason as `keys.json` names it.
    pub const fn reason(self) -> &'static str {
        match self {
            KeyTextError::MixedCase => "mixed case",
            KeyTextError::NoSeparator => "no separator",
            KeyTextError::BadCharacter => "bad character",
            KeyTextError::BadChecksum => "bad checksum",
            KeyTextError::Bech32Checksum => "bech32 checksum, not bech32m",
            KeyTextError::WrongHrp => "wrong hrp",
            KeyTextError::NonzeroPadding => "nonzero padding",
            KeyTextError::WrongLength => "wrong length",
        }
    }
}

impl fmt::Display for KeyTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for KeyTextError {}

impl From<KeyTextError> for Error {
    fn from(e: KeyTextError) -> Self {
        Error::Key(e.reason().to_string())
    }
}

/// Decodes key text expecting the role's HRP (SPEC §1): all lower or all upper case, bech32m checksum, the HRP,
/// zero padding, 32 bytes. Checks run in that order after the separator and charset.
pub fn key_from_text(text: &str, role: KeyRole) -> Result<PublicKey, KeyTextError> {
    let has_upper = text.bytes().any(|b| b.is_ascii_uppercase());
    let has_lower = text.bytes().any(|b| b.is_ascii_lowercase());
    if has_upper && has_lower {
        return Err(KeyTextError::MixedCase);
    }
    let lower = text.to_ascii_lowercase();
    let pos = lower.rfind('1').filter(|&p| p >= 1).ok_or(KeyTextError::NoSeparator)?;
    let (hrp, data) = (&lower.as_bytes()[..pos], &lower.as_bytes()[pos + 1..]);
    if data.len() < 6 {
        return Err(KeyTextError::BadCharacter);
    }
    let groups: Vec<u8> = data
        .iter()
        .map(|c| CHARSET.iter().position(|x| x == c).map(|p| p as u8))
        .collect::<Option<_>>()
        .ok_or(KeyTextError::BadCharacter)?;
    match polymod(hrp_expand(hrp).chain(groups.iter().copied())) {
        BECH32M_CONST => {}
        BECH32_CONST => return Err(KeyTextError::Bech32Checksum),
        _ => return Err(KeyTextError::BadChecksum),
    }
    if hrp != role.hrp().as_bytes() {
        return Err(KeyTextError::WrongHrp);
    }
    let bytes = from_groups(&groups[..groups.len() - 6]).ok_or(KeyTextError::NonzeroPadding)?;
    let key: [u8; 32] = bytes.try_into().map_err(|_| KeyTextError::WrongLength)?;
    Ok(PublicKey(key))
}

/// The fingerprint shown to users: the 16 data characters after `szn1` (or `szd1` for a device), 80 bits.
pub fn fingerprint(key: &PublicKey, role: KeyRole) -> String {
    key_to_text(key, role)[4..4 + FINGERPRINT_LEN].to_string()
}

/// The prefix of a follow link.
pub const FOLLOW_LINK_PREFIX: &str = "sazanami://follow/";

/// A follow link for an identity key: `sazanami://follow/<key>` (SPEC §1).
pub fn follow_link(identity: &PublicKey) -> String {
    format!("{FOLLOW_LINK_PREFIX}{}", key_to_text(identity, KeyRole::Identity))
}

/// The identity key of a follow link, or of a bare identity key (surrounding whitespace ignored).
pub fn parse_follow(text: &str) -> Result<PublicKey, KeyTextError> {
    let t = text.trim();
    key_from_text(t.strip_prefix(FOLLOW_LINK_PREFIX).unwrap_or(t), KeyRole::Identity)
}

/// The text signed for an entry: `"SZE1" || entry_bytes` (SPEC §5).
pub fn signing_input(entry_bytes: &[u8]) -> Vec<u8> {
    [b"SZE1".as_slice(), entry_bytes].concat()
}

/// An ed25519 secret key (root or device). The bytes are wiped when it is dropped.
pub struct SecretKey(SigningKey);

impl SecretKey {
    /// A new random key from the operating system's generator.
    pub fn generate() -> Result<Self> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| Error::Backend(Box::new(std::io::Error::other(e.to_string()))))?;
        let key = Self::from_seed(&seed);
        seed.fill(0);
        Ok(key)
    }

    /// The key with this RFC 8032 seed (the 32-byte secret key).
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }

    /// The 32-byte seed, for writing the key file.
    pub fn seed(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    /// The public key.
    pub fn public(&self) -> PublicKey {
        PublicKey(self.0.verifying_key().to_bytes())
    }

    /// The ed25519 signature of `message`.
    pub fn sign(&self, message: &[u8]) -> Signature {
        Signature(self.0.sign(message).to_bytes())
    }

    /// Encodes and signs an entry; `None` for an [`crate::entry::EntryBody::Uninterpreted`] body. The caller makes
    /// sure the entry's `signer` is this key.
    pub fn sign_entry(&self, entry: &crate::entry::Entry) -> Option<SignedEntry> {
        entry.encode().map(|b| self.sign_entry_bytes(b))
    }

    /// [`SecretKey::sign_entry`] for an entry of a private group (SPEC §13): `group` goes into the entry map.
    pub fn sign_entry_in(
        &self,
        entry: &crate::entry::Entry,
        group: Option<&crate::id::GroupId>,
    ) -> Option<SignedEntry> {
        entry.encode_in(group).map(|b| self.sign_entry_bytes(b))
    }

    /// Signs entry bytes: `[entry_bytes, sig]` with the signature over `"SZE1" || entry_bytes`. The caller makes
    /// sure the entry's `signer` is this key.
    pub fn sign_entry_bytes(&self, entry_bytes: Vec<u8>) -> SignedEntry {
        let sig = self.sign(&signing_input(&entry_bytes));
        SignedEntry { entry_bytes, sig }
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey(public {:?})", self.public())
    }
}

/// Strict ed25519 verification (`verify_strict`: no small-order keys or `R`, canonical `S`) of `sig` by `signer`
/// over `message`.
pub fn verify(signer: &PublicKey, message: &[u8], sig: &Signature) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(signer.as_bytes()) else { return false };
    vk.verify_strict(message, &ed25519_dalek::Signature::from_bytes(&sig.0)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_case() {
        let key = SecretKey::from_seed(&[7; 32]).public();
        let t = key_to_text(&key, KeyRole::Identity);
        assert_eq!(t.len(), KEY_TEXT_LEN);
        assert_eq!(key_from_text(&t, KeyRole::Identity), Ok(key));
        assert_eq!(key_from_text(&t.to_uppercase(), KeyRole::Identity), Ok(key));
        assert_eq!(key_from_text(&t, KeyRole::Device), Err(KeyTextError::WrongHrp));
        assert_eq!(parse_follow(&follow_link(&key)), Ok(key));
        assert_eq!(parse_follow(&format!(" {t}\n")), Ok(key));
        assert_eq!(fingerprint(&key, KeyRole::Identity), t[4..20]);
    }

    #[test]
    fn sign_and_verify() {
        let sk = SecretKey::generate().unwrap();
        let signed = sk.sign_entry_bytes(b"\xa0".to_vec());
        assert!(verify(&sk.public(), &signing_input(&signed.entry_bytes), &signed.sig));
        assert!(!verify(&sk.public(), &signed.entry_bytes, &signed.sig));
        assert!(!verify(&PublicKey([0; 32]), &signing_input(&signed.entry_bytes), &signed.sig));
        assert_eq!(SecretKey::from_seed(&sk.seed()).public(), sk.public());
    }
}
