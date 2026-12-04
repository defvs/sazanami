//! The artist names in a credit ("A feat. B", "A & B").
//!
//! "feat.", "ft.", "featuring", "vs." and a bracketed "(feat. B)" always separate names. "&", ",", "and", "x", "×",
//! "/", "+", "、" and ";" only do when the parts they make are names the library credits on their own elsewhere:
//! "Kōzō Arai & Anaïs Ferrand" is two artists when "Anaïs Ferrand" is credited alone somewhere, and "Simon &
//! Garfunkel" stays one. Placeholders such as "Various Artists" name no one. Names compare by their SPEC §11 form.

use std::collections::{HashMap, HashSet};

use szn_model::search::normalise;

/// Separators that always split, lowercase, with their spaces.
const STRONG: &[&str] = &[" featuring ", " feat. ", " feat ", " ft. ", " ft ", " vs. ", " vs ", " versus "];
/// Bracketed openers that always split: "(feat. B)".
const BRACKETED: &[&str] = &["featuring ", "feat. ", "feat ", "ft. ", "ft "];
/// Separators that split only between known names.
const WEAK: &[&str] = &[" & ", ", ", " and ", " x ", " × ", "×", " / ", " + ", "、", "; ", " with "];
/// Credits that name no one (compared in their SPEC §11 form).
const PLACEHOLDERS: &[&str] =
    &["various artists", "various", "va", "v.a.", "v/a", "unknown artist", "unknown", "[unknown]", "[unknown artist]"];

/// Splits `credit` at the strong separators.
fn strong_pieces(credit: &str) -> Vec<&str> {
    let low = credit.to_ascii_lowercase();
    let b = low.as_bytes();
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    let mut close: Option<u8> = None;
    let mut i = 0;
    'scan: while i < b.len() {
        if close.is_none() && (b[i] == b'(' || b[i] == b'[') {
            for p in BRACKETED {
                if b[i + 1..].starts_with(p.as_bytes()) {
                    cuts.push((i, i + 1 + p.len()));
                    close = Some(if b[i] == b'(' { b')' } else { b']' });
                    i += 1 + p.len();
                    continue 'scan;
                }
            }
        }
        if close == Some(b[i]) {
            cuts.push((i, i + 1));
            close = None;
            i += 1;
            continue;
        }
        for p in STRONG {
            if b[i..].starts_with(p.as_bytes()) {
                cuts.push((i, i + p.len()));
                i += p.len();
                continue 'scan;
            }
        }
        i += 1;
    }
    let mut out = Vec::new();
    let mut at = 0;
    for (from, to) in cuts.into_iter().chain([(credit.len(), credit.len())]) {
        // Cuts are at ASCII bytes, so on character boundaries.
        let piece = credit[at..from].trim();
        if !piece.is_empty() {
            out.push(piece);
        }
        at = to;
    }
    out
}

/// The tokens of a piece between weak separators, with the separator before each (empty for the first).
fn weak_tokens(piece: &str) -> Vec<(&str, &str)> {
    // ASCII lowercase keeps byte offsets; a separator's bytes start on a character boundary.
    let low = piece.to_ascii_lowercase();
    let bytes = low.as_bytes();
    let mut out = Vec::new();
    let (mut at, mut sep_start, mut i) = (0, 0, 0);
    while i < bytes.len() {
        if let Some(sep) = WEAK.iter().find(|s| bytes[i..].starts_with(s.as_bytes())) {
            out.push((&piece[sep_start..at], &piece[at..i]));
            sep_start = i;
            i += sep.len();
            at = i;
            continue;
        }
        i += 1;
    }
    out.push((&piece[sep_start..at], &piece[at..]));
    out
}

/// Whether a normalised credit names no one.
fn placeholder(norm: &str) -> bool {
    norm.is_empty() || PLACEHOLDERS.contains(&norm)
}

/// Splits credits into artist names, knowing every credit of the library.
#[derive(Default)]
pub struct Splitter {
    /// Normalised pieces credited on their own (after the strong separators).
    known: HashSet<String>,
    /// Answers so far, by credit.
    memo: HashMap<String, Vec<String>>,
}

impl Splitter {
    /// A splitter that knows these credits.
    pub fn new<'a>(credits: impl IntoIterator<Item = &'a str>) -> Self {
        let mut known = HashSet::new();
        let mut seen = HashSet::new();
        for c in credits {
            if !seen.insert(c) {
                continue;
            }
            for p in strong_pieces(c) {
                known.insert(normalise(p));
            }
        }
        Self { known, memo: HashMap::new() }
    }

    /// The artist names of a credit, in order, each once, as written in it.
    pub fn split(&mut self, credit: &str) -> Vec<String> {
        if let Some(v) = self.memo.get(credit) {
            return v.clone();
        }
        let mut out: Vec<String> = Vec::new();
        let mut norms: HashSet<String> = HashSet::new();
        for piece in strong_pieces(credit) {
            for name in self.weak_split(piece) {
                let n = normalise(&name);
                if !placeholder(&n) && norms.insert(n) {
                    out.push(name);
                }
            }
        }
        self.memo.insert(credit.to_owned(), out.clone());
        out
    }

    /// A piece split at weak separators when every part is a known name or a single token, and one is a known name.
    fn weak_split(&self, piece: &str) -> Vec<String> {
        let tokens = weak_tokens(piece);
        if tokens.len() < 2 {
            return vec![piece.to_owned()];
        }
        // The text of tokens i..j with the separators between them.
        let run = |i: usize, j: usize| -> String {
            let mut s = tokens[i].1.to_owned();
            for t in &tokens[i + 1..j] {
                s.push_str(t.0);
                s.push_str(t.1);
            }
            s
        };
        let mut parts: Vec<(String, bool)> = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            // The longest run from i that is a known name, the whole piece excepted.
            let found = (i + 1..=tokens.len())
                .rev()
                .filter(|&j| !(i == 0 && j == tokens.len()))
                .find(|&j| self.known.contains(&normalise(&run(i, j))));
            match found {
                Some(j) => {
                    parts.push((run(i, j), true));
                    i = j;
                }
                None => {
                    parts.push((tokens[i].1.to_owned(), false));
                    i += 1;
                }
            }
        }
        // Unknown tokens next to each other mean a name with separators in it ("Earth, Wind & Fire").
        let lone_unknowns = parts.windows(2).all(|w| w[0].1 || w[1].1);
        if parts.iter().any(|p| p.1) && lone_unknowns {
            parts.into_iter().map(|p| p.0.trim().to_owned()).filter(|p| !p.is_empty()).collect()
        } else {
            vec![piece.to_owned()]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(known: &[&str], credit: &str) -> Vec<String> {
        Splitter::new(known.iter().copied().chain([credit])).split(credit)
    }

    #[test]
    fn strong_separators() {
        assert_eq!(split(&[], "Harbor Lights feat. 七瀬 栞"), ["Harbor Lights", "七瀬 栞"]);
        assert_eq!(split(&[], "A ft. B"), ["A", "B"]);
        assert_eq!(split(&[], "A FEAT. B"), ["A", "B"]);
        assert_eq!(split(&[], "A featuring B vs. C"), ["A", "B", "C"]);
        assert_eq!(split(&[], "Song Maker (feat. Guest One)"), ["Song Maker", "Guest One"]);
        assert_eq!(split(&[], "Song Maker [ft. Guest One]"), ["Song Maker", "Guest One"]);
        assert_eq!(split(&[], "Daft Punk"), ["Daft Punk"]);
    }

    #[test]
    fn weak_separators_need_known_names() {
        assert_eq!(split(&[], "Simon & Garfunkel"), ["Simon & Garfunkel"]);
        assert_eq!(split(&["Anaïs Ferrand"], "Kōzō Arai & Anaïs Ferrand"), ["Kōzō Arai", "Anaïs Ferrand"]);
        assert_eq!(split(&["Lumen Drift"], "Lumen Drift & Søren Lykke"), ["Lumen Drift", "Søren Lykke"]);
        // A known name with a separator in it stays whole.
        assert_eq!(split(&["<b>Null</b> & <i>Void</i>"], "<b>Null</b> & <i>Void</i>"), ["<b>Null</b> & <i>Void</i>"]);
        assert_eq!(
            split(&["<b>Null</b> & <i>Void</i>", "Harbor Lights"], "<b>Null</b> & <i>Void</i>, Harbor Lights"),
            ["<b>Null</b> & <i>Void</i>", "Harbor Lights"]
        );
        assert_eq!(split(&["Earth"], "Earth, Wind & Fire"), ["Earth, Wind & Fire"]);
        assert_eq!(split(&["Mono/Poly"], "Mono/Poly"), ["Mono/Poly"]);
        assert_eq!(split(&["星屑工房"], "雪見 透×星屑工房"), ["雪見 透", "星屑工房"]);
        assert_eq!(split(&["A"], "A, B and C"), ["A, B and C"]);
    }

    #[test]
    fn placeholders_and_repeats() {
        assert!(split(&[], "Various Artists").is_empty());
        assert!(split(&[], "V.A.").is_empty());
        assert_eq!(split(&[], "A feat. a"), ["A"]);
        assert_eq!(split(&["A"], "Various Artists & A"), ["A"]);
    }
}
