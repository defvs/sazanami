//! `phrase.json` (SPEC §5, recovery phrase) through szn-model's phrase encoder and decoder.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use szn_model::phrase::{PhraseError, WORDS, from_words, to_words};
use szn_model::{KeyRole, SecretKey, fingerprint, key_to_text};
use szn_vectors::{array, hash, load, text, uint};

#[test]
fn standard() {
    let v = load("phrase.json");
    let cases = array(&v["standard"]);
    assert_eq!(cases.len(), 8);
    for c in cases {
        let entropy = hash(&c["entropy"]);
        let words = text(&c["words"]);
        assert_eq!(to_words(&entropy), words);
        assert_eq!(from_words(words), Ok(entropy), "{words}");
    }
}

#[test]
fn keys() {
    let v = load("phrase.json");
    for k in array(&v["keys"]) {
        let words = text(&k["words"]);
        assert_eq!(words.split(' ').count(), WORDS);
        assert_eq!(to_words(&hash(&k["seed"])), words, "{}", k["name"]);
        let sk = SecretKey::from_seed(&from_words(words).unwrap());
        assert_eq!(sk.seed(), hash(&k["seed"]));
        let pk = sk.public();
        assert_eq!(pk.0, hash(&k["public"]));
        assert_eq!(key_to_text(&pk, KeyRole::Identity), text(&k["szn"]));
        assert_eq!(fingerprint(&pk, KeyRole::Identity), text(&k["fingerprint"]));
    }
}

#[test]
fn accepted() {
    let v = load("phrase.json");
    for a in array(&v["accepted"]) {
        assert_eq!(from_words(text(&a["text"])), Ok(hash(&a["seed"])), "{}", a["name"]);
    }
}

#[test]
fn invalid() {
    let v = load("phrase.json");
    let cases = array(&v["invalid"]);
    assert_eq!(cases.len(), 9);
    for c in cases {
        let name = text(&c["name"]);
        match from_words(text(&c["text"])).expect_err(name) {
            PhraseError::Count(n) => {
                assert_eq!(text(&c["reason"]), "count", "{name}");
                assert_eq!(n as u64, uint(&c["count"]), "{name}");
            }
            PhraseError::UnknownWord { position, word } => {
                assert_eq!(text(&c["reason"]), "unknown word", "{name}");
                assert_eq!(position as u64, uint(&c["position"]), "{name}");
                assert_eq!(word, text(&c["word"]), "{name}");
            }
            PhraseError::Checksum => assert_eq!(text(&c["reason"]), "checksum", "{name}"),
        }
    }
}
