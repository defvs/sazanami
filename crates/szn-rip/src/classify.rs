//! What each file of a release is (SPEC §5 roles), and the scene's folder names (SPEC §12).

use szn_model::release::FileRole;

/// What a file of a release folder or ZIP is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// An audio file: a track or a disc image.
    Audio,
    /// Any other file, with its role in the record.
    File(FileRole),
}

/// Extensions of the audio files the importer decodes (SPEC §12).
pub const AUDIO: &[&str] = &["flac", "wav", "aif", "aiff", "aifc", "m4a", "wv", "tak", "ape", "tta"];
const IMAGES: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff"];
const COVER_STEMS: &[&str] = &["cover", "folder", "front"];

/// The kind of the file at `path` (relative to the release root, `/` separators), from its name: audio by
/// extension; `.log`, `.cue`, `.m3u`/`.m3u8`/`.pls` and `.pdf` (booklet); an image named `cover`, `folder` or `front`
/// at the root is the cover, an image in a subfolder a scan, any other image or file `other`.
pub fn classify(path: &str) -> Kind {
    let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, e.to_ascii_lowercase()));
    let ext = ext.as_str();
    if AUDIO.contains(&ext) {
        return Kind::Audio;
    }
    Kind::File(match ext {
        "log" => FileRole::Log,
        "cue" => FileRole::Cue,
        "m3u" | "m3u8" | "pls" => FileRole::Playlist,
        "pdf" => FileRole::Booklet,
        e if IMAGES.contains(&e) => {
            if dir.is_empty() && COVER_STEMS.iter().any(|c| stem.eq_ignore_ascii_case(c)) {
                FileRole::Cover
            } else if !dir.is_empty() {
                FileRole::Scan
            } else {
                FileRole::Other
            }
        }
        _ => FileRole::Other,
    })
}

/// A folder name of the form `[YYYY.MM.DD] [Circle] [CATALOG] Title` (SPEC §12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneName {
    /// ISO 8601 `YYYY-MM-DD`.
    pub date: String,
    /// The circle (artist), as written.
    pub circle: String,
    /// The catalog number.
    pub catalog: String,
    /// The title, as written.
    pub title: String,
}

/// Parses a scene folder name. The date must be a real `YYYY.MM.DD` date (month 1–12, day 1–31); the circle and
/// catalog are non-empty and hold no `]`; the title is what follows, trimmed, and must not be empty.
pub fn scene_name(name: &str) -> Option<SceneName> {
    let (date, rest) = bracket(name)?;
    let (circle, rest) = bracket(rest)?;
    let (catalog, rest) = bracket(rest)?;
    let title = rest.trim();
    let d: Vec<&str> = date.split('.').collect();
    let ok = d.len() == 3
        && d[0].len() == 4
        && d[1].len() == 2
        && d[2].len() == 2
        && d.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
        && (1..=12).contains(&d[1].parse::<u32>().ok()?)
        && (1..=31).contains(&d[2].parse::<u32>().ok()?);
    if !ok || circle.trim().is_empty() || catalog.trim().is_empty() || title.is_empty() {
        return None;
    }
    Some(SceneName {
        date: format!("{}-{}-{}", d[0], d[1], d[2]),
        circle: circle.trim().to_owned(),
        catalog: catalog.trim().to_owned(),
        title: title.to_owned(),
    })
}

/// `[x] rest` with optional spaces before the bracket: `(x, rest)`.
fn bracket(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start().strip_prefix('[')?;
    let end = s.find(']')?;
    Some((&s[..end], &s[end + 1..]))
}

/// Compares file names the way people number them: runs of ASCII digits by value, the rest by character.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a, b);
    loop {
        match (a.chars().next(), b.chars().next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let da = a.len() - a.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                let db = b.len() - b.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                let (na, nb) = (a[..da].trim_start_matches('0'), b[..db].trim_start_matches('0'));
                let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (&a[da..], &b[db..]);
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles() {
        assert_eq!(classify("01 a.FLAC"), Kind::Audio);
        assert_eq!(classify("x.log"), Kind::File(FileRole::Log));
        assert_eq!(classify("x.cue"), Kind::File(FileRole::Cue));
        assert_eq!(classify("x.m3u8"), Kind::File(FileRole::Playlist));
        assert_eq!(classify("Cover.jpg"), Kind::File(FileRole::Cover));
        assert_eq!(classify("cover.png"), Kind::File(FileRole::Cover));
        assert_eq!(classify("Scans/Back.jpg"), Kind::File(FileRole::Scan));
        assert_eq!(classify("Scans/Cover.jpg"), Kind::File(FileRole::Scan));
        assert_eq!(classify("Artwork Textless.png"), Kind::File(FileRole::Other));
        assert_eq!(classify("booklet.pdf"), Kind::File(FileRole::Booklet));
        assert_eq!(classify("info.txt"), Kind::File(FileRole::Other));
        assert_eq!(classify("noext"), Kind::File(FileRole::Other));
    }

    #[test]
    fn scene_names() {
        let s = scene_name("[2019.05.05] [Paper Lantern Club] [PLCD-0012] Night Market Swing Revisited").unwrap();
        assert_eq!(s.date, "2019-05-05");
        assert_eq!(s.circle, "Paper Lantern Club");
        assert_eq!(s.catalog, "PLCD-0012");
        assert_eq!(s.title, "Night Market Swing Revisited");
        let s = scene_name("[2026.10.25] [212.kelvin] [CLDX-0007] Frostline").unwrap();
        assert_eq!((s.circle.as_str(), s.title.as_str()), ("212.kelvin", "Frostline"));
        for bad in [
            "SomeLabel - SOME ALBUM TITLE",
            "[2019.13.05] [A] [B] C",
            "[2019.05.5] [A] [B] C",
            "[2019.05.05] [A] [B]",
            "[2019.05.05] [A] C",
            "[2019.05.05] [] [B] C",
        ] {
            assert_eq!(scene_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["10 b.flac", "2 a.flac", "01 c.flac", "1 d.flac"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["01 c.flac", "1 d.flac", "2 a.flac", "10 b.flac"]);
    }
}
