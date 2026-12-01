//! EAC log languages: detection and translation to English, as OPS Logchecker does it (its language tables, in their
//! order). EAC writes logs in the user's interface language; the parser reads English.

use super::lang_data::LANGUAGES;

/// One EAC interface language.
pub(crate) struct Language {
    /// Logchecker's code (`en`, `jp`, `ru`, ...).
    pub code: &'static str,
    /// The language's own name.
    pub name: &'static str,
    /// The English name.
    pub name_english: &'static str,
    /// Strings whose presence (case-insensitive) marks a log in this language.
    pub detect: &'static [&'static str],
    /// Replacements in order: (case-insensitive, translated string, English string).
    pub pairs: &'static [(bool, &'static str, &'static str)],
}

/// The language of an EAC log, by the first table (in Logchecker's order) one of whose marker strings appears.
pub(crate) fn detect(text: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|l| l.detect.iter().any(|s| find_ci(text, s, 0).is_some()))
}

/// The English text of a log in `lang`: every table string replaced by its English form, in table order.
pub(crate) fn translate(text: &str, lang: &Language) -> String {
    let mut t = text.to_owned();
    for &(ci, from, to) in lang.pairs {
        if from.is_empty() {
            continue;
        }
        t = if ci { replace_ci(&t, from, to) } else { t.replace(from, to) };
    }
    t
}

fn fold(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// The byte offset of the first case-insensitive (simple Unicode case folding) match of `needle` in `hay` at or
/// after `from`, and the byte length of the match.
pub(crate) fn find_ci(hay: &str, needle: &str, from: usize) -> Option<(usize, usize)> {
    let first = fold(needle.chars().next()?);
    let mut i = from;
    while i < hay.len() {
        let rel = hay[i..].find(|c: char| fold(c) == first)?;
        let start = i + rel;
        let mut h = hay[start..].chars();
        let mut len = 0;
        let mut ok = true;
        for n in needle.chars() {
            match h.next() {
                Some(c) if fold(c) == fold(n) => len += c.len_utf8(),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            return Some((start, len));
        }
        i = start + hay[start..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn replace_ci(hay: &str, needle: &str, to: &str) -> String {
    let mut out = String::with_capacity(hay.len());
    let mut i = 0;
    while let Some((s, len)) = find_ci(hay, needle, i) {
        out.push_str(&hay[i..s]);
        out.push_str(to);
        i = s + len;
    }
    out.push_str(&hay[i..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_find() {
        assert_eq!(find_ci("abc TRACK def", "track", 0), Some((4, 5)));
        assert_eq!(find_ci("ÄÖ track", "äö", 0), Some((0, 4)));
        assert_eq!(find_ci("abc", "abcd", 0), None);
        assert_eq!(replace_ci("Ja ja JA", "ja", "Yes"), "Yes Yes Yes");
    }

    #[test]
    fn tables() {
        let codes: Vec<&str> = LANGUAGES.iter().map(|l| l.code).collect();
        assert_eq!(
            codes,
            ["bg", "cs", "de", "en", "es", "fr", "it", "jp", "ko", "nl", "pl", "ru", "se", "sk", "sr", "zh"]
        );
        assert!(detect("EAC extraction logfile from 1. June 2014").is_some_and(|l| l.code == "en"));
        assert!(detect("EAC 展開 ログファイル 日付： 2019年").is_some_and(|l| l.code == "jp"));
    }
}
