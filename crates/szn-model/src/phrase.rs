//! The recovery phrase of a root key (SPEC §5): its 32-byte ed25519 seed written as 24 words of the BIP-39 English
//! list.
//!
//! The seed is the BIP-39 entropy, used directly: 256 bits, then the first byte of SHA-256 of the seed as the 8-bit
//! checksum, read as 24 indices of 11 bits (most significant bit first) into the list. There is no PBKDF2 step, no
//! extra passphrase and no BIP-32 derivation. Device keys have no phrase.
//!
//! `szn-vectors`' cross-check compares `phrase.json` with the `bip39` crate.

use std::sync::LazyLock;

use sha2::{Digest, Sha256};

/// Words in a recovery phrase.
pub const WORDS: usize = 24;

/// The BIP-39 English word list, 2048 lines (github.com/bitcoin/bips, `bip-0039/english.txt`).
const LIST_TEXT: &str = include_str!("bip39_english.txt");

/// SHA-256 of [`LIST_TEXT`], as BIP-39 gives it for the English list.
#[cfg(test)]
const LIST_SHA256: &str = "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda";

/// The words in list order, which is sorted (checked by the tests), so that a word's index is found by binary search.
static LIST: LazyLock<Vec<&'static str>> = LazyLock::new(|| LIST_TEXT.lines().collect());

/// Bits per word.
const WORD_BITS: usize = 11;

/// Why a phrase is refused. Checked in this order: the count, then each word in turn, then the checksum.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhraseError {
    /// Not 24 words; the number found.
    #[error("24 words expected, got {0}")]
    Count(usize),
    /// The first word that is not in the list, as it was typed; `position` counts from 1.
    #[error("word {position} ({word:?}) is not in the BIP-39 English list")]
    UnknownWord {
        /// Position in the phrase, from 1.
        position: usize,
        /// The word as typed.
        word: String,
    },
    /// Every word is in the list but the checksum does not match.
    #[error("the words do not check out: one is wrong or out of order")]
    Checksum,
}

/// The first byte of SHA-256 of the seed: the 8 checksum bits of a 256-bit BIP-39 entropy.
fn checksum(seed: &[u8; 32]) -> u8 {
    Sha256::digest(seed)[0]
}

/// The phrase of a root key's seed: 24 lowercase words joined by single spaces.
pub fn to_words(seed: &[u8; 32]) -> String {
    let mut bits = [0u8; 33];
    bits[..32].copy_from_slice(seed);
    bits[32] = checksum(seed);
    let (mut acc, mut n, mut out) = (0u32, 0usize, String::with_capacity(WORDS * 9));
    for &b in &bits {
        acc = (acc << 8) | b as u32;
        n += 8;
        if n >= WORD_BITS {
            n -= WORD_BITS;
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(LIST[((acc >> n) & 0x7ff) as usize]);
            acc &= (1 << n) - 1;
        }
    }
    debug_assert_eq!(n, 0);
    bits.fill(0);
    out
}

/// The seed a phrase encodes. Words are separated by any Unicode whitespace and compared in ASCII lower case; only
/// whole words of the list are accepted (no 4-letter prefixes, no numbering).
pub fn from_words(text: &str) -> Result<[u8; 32], PhraseError> {
    let count = text.split_whitespace().count();
    if count != WORDS {
        return Err(PhraseError::Count(count));
    }
    let mut bits = [0u8; 33];
    let (mut acc, mut n, mut at) = (0u32, 0usize, 0usize);
    for (i, word) in text.split_whitespace().enumerate() {
        let lower = word.bytes().map(|b| b.to_ascii_lowercase());
        let Ok(index) = LIST.binary_search_by(|w| w.bytes().cmp(lower.clone())) else {
            return Err(PhraseError::UnknownWord { position: i + 1, word: word.to_string() });
        };
        acc = (acc << WORD_BITS) | index as u32;
        n += WORD_BITS;
        while n >= 8 {
            n -= 8;
            bits[at] = (acc >> n) as u8;
            at += 1;
            acc &= (1 << n) - 1;
        }
    }
    debug_assert_eq!((at, n), (33, 0));
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&bits[..32]);
    let ok = checksum(&seed) == bits[32];
    bits.fill(0);
    if !ok {
        seed.fill(0);
        return Err(PhraseError::Checksum);
    }
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::keys::SecretKey;

    /// The 256-bit English vectors of github.com/trezor/python-mnemonic (`vectors.json`): entropy, words.
    const TREZOR: [(&str, &str); 8] = [
        (
            "0000000000000000000000000000000000000000000000000000000000000000",
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon \
             abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
        ),
        (
            "7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f",
            "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal \
             winner thank year wave sausage worth title",
        ),
        (
            "8080808080808080808080808080808080808080808080808080808080808080",
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic \
             avoid letter advice cage absurd amount doctor acoustic bless",
        ),
        (
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
        ),
        (
            "68a79eaca2324873eacc50cb9c6eca8cc68ea5d936f98787c60c7ebc74e6ce7c",
            "hamster diagram private dutch cause delay private meat slide toddler razor book happy fancy gospel tennis \
             maple dilemma loan word shrug inflict delay length",
        ),
        (
            "9f6a2878b2520799a44ef18bc7df394e7061a224d2c33cd015b157d746869863",
            "panda eyebrow bullet gorilla call smoke muffin taste mesh discover soft ostrich alcohol speed nation flash \
             devote level hobby quick inner drive ghost inside",
        ),
        (
            "066dca1a2bb7e8a1db2832148ce9933eea0f3ac9548d793112d9a95c9407efad",
            "all hour make first leader extend hole alien behind guard gospel lava path output census museum junior \
             mass reopen famous sing advance salt reform",
        ),
        (
            "f585c11aec520db57dd353c69554b21a89b20fb0650966fa0a9d6f74fd989d8f",
            "void come effort suffer camp survey warrior heavy shoot primary clutch crush open amazing screen patrol \
             group space point ten exist slush involve unfold",
        ),
    ];

    fn seed(hex_text: &str) -> [u8; 32] {
        hex::decode(hex_text).unwrap().try_into().unwrap()
    }

    #[test]
    fn word_list() {
        assert_eq!(hex::encode(Sha256::digest(LIST_TEXT.as_bytes())), LIST_SHA256);
        assert_eq!(LIST.len(), 2048);
        assert!(LIST.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
        assert!(LIST.iter().all(|w| (3..=8).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase())));
        assert_eq!(LIST[0], "abandon");
        assert_eq!(LIST[2047], "zoo");
    }

    #[test]
    fn trezor_vectors() {
        for (entropy, words) in TREZOR {
            assert_eq!(words.split(' ').count(), WORDS);
            assert_eq!(to_words(&seed(entropy)), words, "{entropy}");
            assert_eq!(from_words(words), Ok(seed(entropy)), "{entropy}");
        }
    }

    #[test]
    fn round_trips() {
        for _ in 0..32 {
            let sk = SecretKey::generate().unwrap();
            let words = to_words(&sk.seed());
            assert_eq!(words.split(' ').count(), WORDS);
            assert!(words.bytes().all(|b| b == b' ' || b.is_ascii_lowercase()));
            let back = SecretKey::from_seed(&from_words(&words).unwrap());
            assert_eq!(back.public(), sk.public());
        }
        let words = to_words(&[0x5a; 32]);
        let spaced = format!("\n  {}\t\u{3000}", words.to_uppercase().replace(' ', " \u{a0}\r\n "));
        assert_eq!(from_words(&spaced), Ok([0x5a; 32]));
    }

    proptest! {
        #[test]
        fn any_seed_round_trips(s in any::<[u8; 32]>()) {
            prop_assert_eq!(from_words(&to_words(&s)), Ok(s));
        }
    }

    #[test]
    fn errors() {
        let words: Vec<&str> = TREZOR[4].1.split(' ').collect();
        let phrase = |w: &[&str]| w.join(" ");
        assert_eq!(from_words(&phrase(&words[..23])), Err(PhraseError::Count(23)));
        assert_eq!(from_words(&format!("{} zoo", phrase(&words))), Err(PhraseError::Count(25)));
        assert_eq!(from_words(""), Err(PhraseError::Count(0)));
        assert_eq!(from_words(" \n\t"), Err(PhraseError::Count(0)));
        // A zero-width space is not whitespace: two words joined by it are one unknown word.
        let mut joined = words.clone();
        let two = format!("{}\u{200b}{}", joined[0], joined[1]);
        joined.splice(0..2, [two.as_str(), "zoo"]);
        assert!(matches!(from_words(&phrase(&joined)), Err(PhraseError::UnknownWord { position: 1, .. })));

        let mut typo = words.clone();
        typo[6] = "Abandom";
        let e = from_words(&phrase(&typo)).unwrap_err();
        assert_eq!(e, PhraseError::UnknownWord { position: 7, word: "Abandom".into() });
        assert_eq!(e.to_string(), "word 7 (\"Abandom\") is not in the BIP-39 English list");

        let mut prefix = words.clone();
        prefix[0] = &words[0][..4];
        assert_eq!(prefix[0], "hams");
        assert_eq!(from_words(&phrase(&prefix)), Err(PhraseError::UnknownWord { position: 1, word: "hams".into() }));
        let mut numbered = words.clone();
        numbered[2] = "3.";
        assert_eq!(from_words(&phrase(&numbered)), Err(PhraseError::UnknownWord { position: 3, word: "3.".into() }));

        // The last word holds 3 bits of the seed and the 8 checksum bits.
        let mut last = words.clone();
        last[23] = "lend";
        assert_eq!(from_words(&phrase(&last)), Err(PhraseError::Checksum));
        let mut swapped = words.clone();
        swapped.swap(0, 1);
        assert_eq!(from_words(&phrase(&swapped)), Err(PhraseError::Checksum));
        assert_eq!(PhraseError::Checksum.to_string(), "the words do not check out: one is wrong or out of order");
        assert_eq!(PhraseError::Count(23).to_string(), "24 words expected, got 23");

        // Order: the count before unknown words, the first unknown word, unknown words before the checksum.
        let mut both = typo.clone();
        both[10] = "zzz";
        assert_eq!(from_words(&phrase(&both[..23])), Err(PhraseError::Count(23)));
        assert!(matches!(from_words(&phrase(&both)), Err(PhraseError::UnknownWord { position: 7, .. })));
        let mut unknown_and_bad_sum = swapped.clone();
        unknown_and_bad_sum[20] = "nope";
        assert!(matches!(
            from_words(&phrase(&unknown_and_bad_sum)),
            Err(PhraseError::UnknownWord { position: 21, .. })
        ));
    }
}
