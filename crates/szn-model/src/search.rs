//! Search normalisation (SPEC §11): the same function for indexed text and queries.

use icu_casemap::CaseMapper;
use icu_normalizer::ComposingNormalizerBorrowed;

/// NFKC, full case folding, hiragana to katakana, wave dashes to `~`, long vowel and dash forms to U+30FC, U+2212 to
/// `-`, then runs of whitespace to one space, trimmed.
pub fn normalise(text: &str) -> String {
    let nfkc = ComposingNormalizerBorrowed::new_nfkc().normalize(text);
    let folded = CaseMapper::new().fold_string(&nfkc);
    let mut out = String::with_capacity(folded.len());
    let mut space = false;
    for c in folded.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(match c {
            '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60).expect("katakana"),
            '\u{301c}' | '\u{ff5e}' | '\u{2053}' => '~',
            '\u{2015}' | '\u{2014}' | '\u{2010}' => '\u{30fc}',
            '\u{2212}' => '-',
            c => c,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds() {
        assert_eq!(normalise("  ＴＥＳＴ−０００１\u{3000}げ—む  "), "test-0001 ゲーム");
        assert_eq!(normalise("a-b"), "a-b");
        assert_eq!(normalise("東方〜幻想郷"), "東方~幻想郷");
        assert_eq!(normalise(""), "");
    }
}
