//! Path rules and name mapping (SPEC §10).
//!
//! [`check_path`] is the rule every relative path taken from a record must follow (record validity, SPEC §5);
//! [`check_component`] is the same rule for the single-component fields (`folder`, `container.zip`,
//! `container.root`). [`map_name`] is the mapping the importer and the fallback names apply to one name so that it
//! meets the rules. [`check_collisions`] is the record-level rule: no path equals another or is a folder of another
//! after NFC and full case folding.

use std::collections::HashMap;
use std::fmt;

use icu_casemap::CaseMapper;
use icu_normalizer::ComposingNormalizerBorrowed;

use crate::release::{DiscLayout, Release};

/// Longest component, in UTF-8 bytes.
pub const MAX_COMPONENT_BYTES: usize = 255;
/// Longest path, in UTF-8 bytes.
pub const MAX_PATH_BYTES: usize = 1024;

/// A rule of SPEC §10 that a path breaks. [`PathRule::reason`] gives the reason names of `paths.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathRule {
    /// The path is not in NFC.
    NotNfc,
    /// The path is over 1024 bytes.
    PathTooLong,
    /// A component is empty (also an empty path, a leading or trailing `/`, or `//`).
    EmptyComponent,
    /// A component is `.` or `..`.
    DotComponent,
    /// A component holds U+0000–U+001F or U+007F.
    ControlCharacter,
    /// A component holds one of `\ : * ? " < > |`.
    ForbiddenCharacter,
    /// A component is a Windows reserved name, alone or before its first dot, in any case.
    ReservedName,
    /// A component ends in `.` or a space.
    EndsInDotOrSpace,
    /// A component is over 255 bytes.
    ComponentTooLong,
    /// A field that must be one component (`folder`, `container.zip`, `container.root`) holds a `/`.
    NotOneComponent,
}

impl PathRule {
    /// The reason as `paths.json` names it.
    pub const fn reason(self) -> &'static str {
        match self {
            PathRule::NotNfc => "not NFC",
            PathRule::PathTooLong => "path over 1024 bytes",
            PathRule::EmptyComponent => "empty component",
            PathRule::DotComponent => "dot component",
            PathRule::ControlCharacter => "control character",
            PathRule::ForbiddenCharacter => "forbidden character",
            PathRule::ReservedName => "reserved name",
            PathRule::EndsInDotOrSpace => "ends in dot or space",
            PathRule::ComponentTooLong => "component over 255 bytes",
            PathRule::NotOneComponent => "not one component",
        }
    }
}

impl fmt::Display for PathRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

fn is_control(c: char) -> bool {
    c < '\u{20}' || c == '\u{7f}'
}

const FORBIDDEN: [char; 8] = ['\\', ':', '*', '?', '"', '<', '>', '|'];

/// The characters that [`map_name`] replaces by their full-width forms (U+FF00 + code − 0x20).
const TO_FULL_WIDTH: [char; 9] = ['\\', ':', '*', '?', '"', '<', '>', '|', '/'];

/// Whether `component` is a Windows reserved name (CON, PRN, AUX, NUL, COM1–COM9, COM¹–COM³, LPT1–LPT9,
/// LPT¹–LPT³), alone or before its first dot, in any case.
///
/// Letters compare ASCII case-insensitively. No non-ASCII character upper-cases to a letter of these names (the
/// ones that upper-case to ASCII give S, I, F, L and T), so this equals a full Unicode upper-case comparison.
pub fn is_reserved(component: &str) -> bool {
    let base = component.split('.').next().unwrap_or("");
    let b = base.as_bytes();
    let three = |name: &str| b.len() >= 3 && b[..3].eq_ignore_ascii_case(name.as_bytes());
    if b.len() == 3 {
        return ["CON", "PRN", "AUX", "NUL"].iter().any(|n| three(n));
    }
    if !(three("COM") || three("LPT")) {
        return false;
    }
    let rest = &base[3..];
    let mut chars = rest.chars();
    matches!((chars.next(), chars.next()), (Some('1'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None))
}

fn component_rule(c: &str) -> Option<PathRule> {
    if c.is_empty() {
        Some(PathRule::EmptyComponent)
    } else if c == "." || c == ".." {
        Some(PathRule::DotComponent)
    } else if c.chars().any(is_control) {
        Some(PathRule::ControlCharacter)
    } else if c.contains(FORBIDDEN) {
        Some(PathRule::ForbiddenCharacter)
    } else if is_reserved(c) {
        Some(PathRule::ReservedName)
    } else if c.ends_with(['.', ' ']) {
        Some(PathRule::EndsInDotOrSpace)
    } else if c.len() > MAX_COMPONENT_BYTES {
        Some(PathRule::ComponentTooLong)
    } else {
        None
    }
}

/// Checks a relative path from a record against the path rules of SPEC §10, in the order `paths.json` reports
/// them: NFC, path length, then each component in turn (empty, `.`/`..`, control characters, forbidden characters,
/// reserved names, trailing dot or space, length).
pub fn check_path(path: &str) -> Result<(), PathRule> {
    if !ComposingNormalizerBorrowed::new_nfc().is_normalized(path) {
        return Err(PathRule::NotNfc);
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(PathRule::PathTooLong);
    }
    match path.split('/').find_map(component_rule) {
        Some(rule) => Err(rule),
        None => Ok(()),
    }
}

/// Checks a field that must be a single component (`folder`, `container.zip`, `container.root`): the path rules,
/// and no `/`.
pub fn check_component(name: &str) -> Result<(), PathRule> {
    check_path(name)?;
    if name.contains('/') {
        return Err(PathRule::NotOneComponent);
    }
    Ok(())
}

/// Cuts `s` to at most 255 bytes at a character boundary, then removes trailing dots and spaces (steps 4 and 5).
fn truncate_and_trim(mut s: String) -> String {
    if s.len() > MAX_COMPONENT_BYTES {
        let mut end = MAX_COMPONENT_BYTES;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    let kept = s.trim_end_matches(['.', ' ']).len();
    s.truncate(kept);
    s
}

/// Maps one name (a single component, `/` included as a character) so that it meets the path rules, in the order of
/// SPEC §10: control characters removed, NFC, `\ : * ? " < > | /` to their full-width forms, truncated to 255 bytes
/// at a character boundary, trailing dots and spaces removed, `_` after a reserved name's reserved part (then steps
/// 4 and 5 again if that made it too long), and `_` for a name left empty.
///
/// The result always passes [`check_component`].
pub fn map_name(name: &str) -> String {
    let without_controls: String = name.chars().filter(|&c| !is_control(c)).collect();
    let nfc = ComposingNormalizerBorrowed::new_nfc().normalize(&without_controls);
    let full_width: String = nfc
        .chars()
        .map(|c| if TO_FULL_WIDTH.contains(&c) { char::from_u32(c as u32 + 0xfee0).unwrap_or(c) } else { c })
        .collect();
    let mut s = truncate_and_trim(full_width);
    if is_reserved(&s) {
        let at = s.find('.').unwrap_or(s.len());
        s.insert(at, '_');
        if s.len() > MAX_COMPONENT_BYTES {
            s = truncate_and_trim(s);
        }
    }
    if s.is_empty() {
        s.push('_');
    }
    s
}

/// The key two paths of one record are compared by: NFC, then Unicode default full case folding.
pub fn collision_key(path: &str) -> String {
    let nfc = ComposingNormalizerBorrowed::new_nfc().normalize(path);
    CaseMapper::new().fold_string(&nfc).into_owned()
}

/// Two paths of one record that may not appear together (SPEC §5): equal after NFC and full case folding, or the
/// first is a folder of the second (`a` with `a/b`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathCollision {
    /// The two paths are equal after NFC and full case folding.
    Equal(String, String),
    /// The first path is a folder of the second.
    FolderOf(String, String),
}

impl PathCollision {
    /// The reason as `paths.json` names it.
    pub const fn reason(&self) -> &'static str {
        match self {
            PathCollision::Equal(..) => "paths equal",
            PathCollision::FolderOf(..) => "path is a folder of another",
        }
    }
}

impl fmt::Display for PathCollision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathCollision::Equal(a, b) => write!(f, "{a:?} and {b:?} are equal after case folding"),
            PathCollision::FolderOf(a, b) => write!(f, "{a:?} is a folder of {b:?}"),
        }
    }
}

/// Checks that no two of `paths` are equal, and that none is a folder of another, after NFC and full case folding.
///
/// The caller passes each path once where SPEC lets paths be shared (the tracks of one image disc share their
/// image's path). Equality is reported before folders, each for the first pair in input order.
pub fn check_collisions<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<(), PathCollision> {
    let paths: Vec<&str> = paths.into_iter().collect();
    let keys: Vec<String> = paths.iter().map(|p| collision_key(p)).collect();
    let mut first: HashMap<&str, usize> = HashMap::with_capacity(keys.len());
    for (i, k) in keys.iter().enumerate() {
        if let Some(&j) = first.get(k.as_str()) {
            return Err(PathCollision::Equal(paths[j].to_string(), paths[i].to_string()));
        }
        first.insert(k.as_str(), i);
    }
    for (i, k) in keys.iter().enumerate() {
        for (at, _) in k.match_indices('/') {
            if let Some(&j) = first.get(&k[..at]) {
                return Err(PathCollision::FolderOf(paths[j].to_string(), paths[i].to_string()));
            }
        }
    }
    Ok(())
}

/// Every track and file path of a release, as [`check_collisions`] takes them: the tracks of an image disc give each
/// distinct path once (they share their image's path), every other track and file gives its path.
pub fn release_paths(release: &Release) -> Vec<&str> {
    let mut out = Vec::new();
    for disc in &release.discs {
        let image = disc.cd.as_ref().is_some_and(|cd| cd.layout == DiscLayout::Image);
        let start = out.len();
        for path in disc.tracks.iter().filter_map(|t| t.path.as_deref()) {
            if !(image && out[start..].contains(&path)) {
                out.push(path);
            }
        }
    }
    out.extend(release.files.iter().filter_map(|f| f.path.as_deref()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved() {
        for r in ["CON", "con", "Con.txt", "nul.tar.gz", "COM1", "com9.flac", "LPT5", "COM¹", "com².x", "lpt³"] {
            assert!(is_reserved(r), "{r}");
        }
        for r in ["CONSOLE", "COM10", "COM0", "LPT", "COM", "COM⁴", "com1x", "con_", ".con", "", "CO", "ＣＯＮ"] {
            assert!(!is_reserved(r), "{r}");
        }
    }

    #[test]
    fn components() {
        assert_eq!(check_component("a/b"), Err(PathRule::NotOneComponent));
        assert_eq!(check_component("a"), Ok(()));
        assert_eq!(check_component("CON"), Err(PathRule::ReservedName));
    }

    #[test]
    fn mapping_meets_the_rules() {
        for name in ["", "...", "\u{1}\u{2}", " . ", "e\u{1}\u{301}", "CON", "<\u{338}", "a/b", "con.", "COM³.x"] {
            let m = map_name(name);
            assert_eq!(check_component(&m), Ok(()), "{name:?} -> {m:?}");
        }
        assert_eq!(map_name("e\u{1}\u{301}"), "é");
    }

    #[test]
    fn collisions() {
        assert!(check_collisions(["a", "b", "a/b"]).is_err());
        assert_eq!(
            check_collisions(["Cover.jpg", "x", "cover.JPG"]),
            Err(PathCollision::Equal("Cover.jpg".into(), "cover.JPG".into()))
        );
        assert_eq!(
            check_collisions(["SCANS/Back.jpg", "Scans"]),
            Err(PathCollision::FolderOf("Scans".into(), "SCANS/Back.jpg".into()))
        );
        assert_eq!(check_collisions(["Scans.jpg", "Scans/Back.jpg", "a b", "a/b"]), Ok(()));
    }
}
