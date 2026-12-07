//! The artist names in a credit ("A feat. B", "A & B").
//!
//! A credit whose file lists its artists one by one, as MusicBrainz Picard writes them (`ARTISTS` for `ARTIST`,
//! `ALBUMARTISTS` for `ALBUMARTIST`), splits as the list says, when the list matches the credit (see [`listed`]):
//! "A feat. B & C" with `ARTISTS` A, B and C names A, B and C, wherever that credit is found. The names such lists
//! give also count as names the library credits on their own, and one of them stays whole in any credit.
//!
//! Other credits split by rules. "feat.", "ft.", "featuring", "vs." and a bracketed "(feat. B)" always separate names.
//! "&", ",", "and", "x", "×", "/", "+", "、", ";" and "with" only do when the parts they make are names the library
//! credits on their own elsewhere: "Kōzō Arai & Anaïs Ferrand" is two artists when "Anaïs Ferrand" is credited alone
//! somewhere, and "Simon & Garfunkel" stays one. Placeholders such as "Various Artists" name no one. Names compare by
//! their SPEC §11 form.

use std::collections::hash_map::Entry;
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
/// Words that join the names of a listed credit (MusicBrainz join phrases), in their SPEC §11 form.
const JOIN_WORDS: &[&str] = &[
    "feat",
    "ft",
    "featuring",
    "vs",
    "versus",
    "and",
    "x",
    "with",
    "w",
    "cv",
    "pres",
    "presents",
    "meets",
    "meet",
    "und",
    "et",
    "y",
    "e",
    "con",
    "avec",
    "mit",
    "starring",
];
/// The most values of a list, the longest credit (bytes) [`listed`] looks at, and the longest join text it takes.
const MAX_LISTED: usize = 64;
const MAX_CREDIT: usize = 2048;
const MAX_JOIN: usize = 64;

/// A credit with the names listed for it ([`listed`]).
pub type Listed = (String, Vec<String>);

/// The names a list of artists gives a credit (a file's `ARTISTS` values for its `ARTIST`, `ALBUMARTISTS` for its
/// `ALBUMARTIST`), when the list matches the credit: in their SPEC §11 forms, the values are found in the credit in
/// their order, without overlapping, and what is left is join text. Nothing comes before the first value or after the
/// last but spaces and punctuation; between two values, only spaces and punctuation, join words ("feat.", "and",
/// "x", "with", "(CV: "…), or a single other word on its own ("meets", "XOR"). A list that names someone the credit
/// does not, or misses someone it does (stale tags, a credit edited since), gives nothing. A single value holding `/`
/// is also tried as values joined by `/` (how Picard writes several values in ID3v2.3).
pub fn listed(credit: &str, values: &[String]) -> Option<Vec<String>> {
    let values: Vec<&str> = values.iter().map(|v| v.trim()).filter(|v| !v.is_empty()).collect();
    if values.is_empty() || values.len() > MAX_LISTED || credit.len() > MAX_CREDIT {
        return None;
    }
    let c = normalise(credit);
    let fits = |values: &[&str]| {
        let norms: Vec<String> = values.iter().map(|v| normalise(v)).collect();
        !norms.iter().any(String::is_empty) && fits_from(&c, 0, &norms, &mut HashSet::new())
    };
    if fits(&values) {
        return Some(values.into_iter().map(str::to_owned).collect());
    }
    if let [one] = values[..] {
        let parts: Vec<&str> = one.split('/').map(str::trim).filter(|p| !p.is_empty()).collect();
        if parts.len() > 1 && fits(&parts) {
            return Some(parts.into_iter().map(str::to_owned).collect());
        }
    }
    None
}

/// Whether `values` (from the first; none empty) are found in `c` from byte `at` on, with join text around them, at
/// most [`MAX_JOIN`] bytes of it before each. `failed` holds the (values left, position) already tried.
fn fits_from(c: &str, at: usize, values: &[String], failed: &mut HashSet<(usize, usize)>) -> bool {
    let Some((v, rest)) = values.split_first() else { return bare(&c[at..]) };
    if failed.contains(&(values.len(), at)) {
        return false;
    }
    let first = at == 0;
    let end = c.floor_char_boundary(at.saturating_add(MAX_JOIN + v.len()).min(c.len()));
    let mut from = at;
    while let Some(i) = c[from..end].find(v.as_str()) {
        let start = from + i;
        let gap = &c[at..start];
        if !(if first { bare(gap) } else { joins(gap) }) {
            if first {
                break;
            }
        } else if fits_from(c, start + v.len(), rest, failed) {
            return true;
        }
        from = start + c[start..].chars().next().map_or(1, char::len_utf8);
    }
    failed.insert((values.len(), at));
    false
}

/// Text without letters or digits.
fn bare(gap: &str) -> bool {
    !gap.chars().any(char::is_alphanumeric)
}

/// Whether the text between two names of a credit (in its SPEC §11 form) joins them: not nothing, and join words
/// with spaces and punctuation, or one other word on its own (between spaces, unless in a script written without
/// them, as "と").
fn joins(gap: &str) -> bool {
    let mut words = gap.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let one = gap.trim();
    let spaced = gap.starts_with(char::is_whitespace) && gap.ends_with(char::is_whitespace);
    !gap.is_empty()
        && (words.all(|w| JOIN_WORDS.contains(&w))
            || (one.chars().all(char::is_alphanumeric) && (spaced || one.chars().all(|c| c >= '\u{3000}'))))
}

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
    /// Normalised pieces credited on their own (after the strong separators), and the names of lists.
    known: HashSet<String>,
    /// The names listed for credits ([`listed`]), by the credit's normalised form: the first list given for it.
    lists: HashMap<String, Vec<String>>,
    /// The normalised names of lists.
    listed: HashSet<String>,
    /// Answers so far, by credit.
    memo: HashMap<String, Vec<String>>,
}

impl Splitter {
    /// A splitter that knows these credits.
    pub fn new<'a>(credits: impl IntoIterator<Item = &'a str>) -> Self {
        Self::with_lists(credits, &[])
    }

    /// A splitter that knows these credits, and the names listed for some (credits with their [`listed`] names).
    pub fn with_lists<'a>(credits: impl IntoIterator<Item = &'a str>, lists: &[Listed]) -> Self {
        let mut s = Self::default();
        for (credit, names) in lists {
            if let Entry::Vacant(e) = s.lists.entry(normalise(credit)) {
                for n in names.iter().map(|n| normalise(n)).filter(|n| !placeholder(n)) {
                    s.known.insert(n.clone());
                    s.listed.insert(n);
                }
                e.insert(names.clone());
            }
        }
        let mut seen = HashSet::new();
        for c in credits {
            if !seen.insert(c) || (!s.lists.is_empty() && s.lists.contains_key(&normalise(c))) {
                continue;
            }
            for p in strong_pieces(c) {
                s.known.insert(normalise(p));
            }
        }
        s
    }

    /// The artist names of a credit, in order, each once, as written in it (as listed, for a listed credit).
    pub fn split(&mut self, credit: &str) -> Vec<String> {
        if let Some(v) = self.memo.get(credit) {
            return v.clone();
        }
        let names: Vec<String> = match self.lists.get(&normalise(credit)) {
            Some(l) => l.clone(),
            None => strong_pieces(credit).into_iter().flat_map(|p| self.weak_split(p)).collect(),
        };
        let mut out: Vec<String> = Vec::new();
        let mut norms: HashSet<String> = HashSet::new();
        for name in names {
            let n = normalise(&name);
            if !placeholder(&n) && norms.insert(n) {
                out.push(name);
            }
        }
        self.memo.insert(credit.to_owned(), out.clone());
        out
    }

    /// A piece split at weak separators when every part is a known name or a single token, and one is a known name;
    /// a listed name stays whole.
    fn weak_split(&self, piece: &str) -> Vec<String> {
        if !self.listed.is_empty() && self.listed.contains(&normalise(piece)) {
            return vec![piece.to_owned()];
        }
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

    fn list(credit: &str, values: &[&str]) -> Option<Vec<String>> {
        listed(credit, &values.iter().map(|v| v.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn lists_that_match_their_credit() {
        assert_eq!(list("A feat. B & C", &["A", "B", "C"]).unwrap(), ["A", "B", "C"]);
        assert_eq!(
            list("Kōzō Arai & Anaïs Ferrand", &[" KŌZŌ ARAI", "Anaïs  Ferrand"]).unwrap(),
            ["KŌZŌ ARAI", "Anaïs  Ferrand"]
        );
        assert_eq!(list("七瀬 栞 (CV: 雪見 透)", &["七瀬 栞", "雪見 透"]).unwrap(), ["七瀬 栞", "雪見 透"]);
        assert_eq!(list("Antistar XOR Windsun", &["Antistar", "Windsun"]).unwrap(), ["Antistar", "Windsun"]);
        assert_eq!(list("雪見 透と星屑工房", &["雪見 透", "星屑工房"]).unwrap(), ["雪見 透", "星屑工房"]);
        assert_eq!(list("A, B, C and D", &["A", "B", "C", "D"]).unwrap(), ["A", "B", "C", "D"]);
        assert_eq!(list("Simon & Garfunkel", &["Simon & Garfunkel"]).unwrap(), ["Simon & Garfunkel"]);
        // A name found inside another word first.
        assert_eq!(list("Joanna feat. Ann", &["Joanna", "Ann"]).unwrap(), ["Joanna", "Ann"]);
        assert_eq!(list("Ann x Joanna", &["Ann", "Joanna"]).unwrap(), ["Ann", "Joanna"]);
        // ID3v2.3 values joined by "/"; a name with "/" in it stays whole.
        assert_eq!(list("A feat. B & C", &["A/B/C"]).unwrap(), ["A", "B", "C"]);
        assert_eq!(list("AC/DC", &["AC/DC"]).unwrap(), ["AC/DC"]);
    }

    #[test]
    fn stale_lists_give_nothing() {
        assert_eq!(list("A feat. B & D", &["A", "B"]), None, "D is not listed");
        assert_eq!(list("A & D feat. B", &["A", "B"]), None, "D is not listed");
        assert_eq!(list("D feat. A & B", &["A", "B"]), None, "D is not listed");
        assert_eq!(list("A feat. B", &["A", "B", "C"]), None, "C is not credited");
        assert_eq!(list("X feat. B", &["A", "B"]), None, "A was renamed");
        assert_eq!(list("Annabelle Lee", &["Anna", "Lee"]), None);
        assert_eq!(list("AB", &["A", "B"]), None);
        assert_eq!(list("A", &[]), None);
        assert_eq!(list("A", &["", " "]), None);
        assert_eq!(list("A feat. B", &["A/C"]), None);
        // Bounded: many repeats of one name do not take long.
        let credit = vec!["a"; 1000].join(" ");
        assert_eq!(list(&credit, &vec!["a"; 64]), None);
    }

    #[test]
    fn listed_credits_split_as_listed() {
        let lists = |l: &[(&str, &[&str])]| -> Vec<(String, Vec<String>)> {
            l.iter().map(|(c, n)| (c.to_string(), n.iter().map(|x| x.to_string()).collect())).collect()
        };
        let credits = ["A feat. B & C", "B & C & D", "D", "Simon", "Simon & Garfunkel feat. X", "V.A."];
        let l = lists(&[
            ("A feat. B & C", &["A", "B", "C"]),
            ("a feat. b & c", &["A", "B & C"]),
            ("Simon & Garfunkel", &["Simon & Garfunkel"]),
            ("V.A.", &["V.A."]),
        ]);
        let mut sp = Splitter::with_lists(credits, &l);
        assert_eq!(sp.split("A feat. B & C"), ["A", "B", "C"]);
        assert_eq!(sp.split("A  FEAT. B & C"), ["A", "B", "C"], "the first list given for the credit");
        // Listed names are known names: other credits of them split.
        assert_eq!(sp.split("B & C"), ["B", "C"]);
        // A listed credit's pieces are not known names ("B & C" is not one).
        assert_eq!(sp.split("B & C & D"), ["B", "C", "D"]);
        // A listed name stays whole, though "Simon" is credited alone.
        assert_eq!(sp.split("Simon & Garfunkel feat. X"), ["Simon & Garfunkel", "X"]);
        assert!(sp.split("V.A.").is_empty());
        // Without lists, the rules.
        let mut sp = Splitter::new(credits);
        assert_eq!(sp.split("A feat. B & C"), ["A", "B & C"]);
        assert_eq!(sp.split("B & C & D"), ["B & C", "D"]);
        assert_eq!(sp.split("Simon & Garfunkel feat. X"), ["Simon", "Garfunkel", "X"]);
    }

    #[test]
    fn placeholders_and_repeats() {
        assert!(split(&[], "Various Artists").is_empty());
        assert!(split(&[], "V.A.").is_empty());
        assert_eq!(split(&[], "A feat. a"), ["A"]);
        assert_eq!(split(&["A"], "Various Artists & A"), ["A"]);
    }
}
