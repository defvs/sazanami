//! ZIP member names (SPEC §10, §12): decoded for display and paths, raw bytes kept to find the member again, and
//! absolute or `..` names refused.
//!
//! A name is UTF-8 when its entry has the language encoding flag (bit 11) set; the zip crate also gives an Info-ZIP
//! Unicode Path extra field (0x7075) as a UTF-8 name with that flag. The names without the flag are decoded together,
//! with one encoding for the whole archive (one tool wrote them): ASCII when they all are; UTF-8 when they are all
//! valid UTF-8 (many tools write UTF-8 without the flag); Shift_JIS (CP932) when they all decode as Shift_JIS and one
//! has a double-byte character (Japanese Windows zippers); a CJK encoding `chardetng` guesses when they all decode in
//! it; else CP437, the ZIP default.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{BIG5, EUC_JP, EUC_KR, Encoding, GBK, SHIFT_JIS};

/// One member's name as stored: the bytes `ZipFile::name_raw` gives and the language encoding flag.
#[derive(Clone, Copy, Debug)]
pub struct RawName<'a> {
    /// The raw name bytes.
    pub raw: &'a [u8],
    /// Bit 11 of the entry's flags: the name is UTF-8.
    pub utf8: bool,
}

/// A decoded member name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberName {
    /// The raw bytes, to find the member again (`FileRef::ZipMember::raw_name`).
    pub raw: Vec<u8>,
    /// The name's components (`\` and `/` both separate; empty and `.` components are dropped).
    pub components: Vec<String>,
    /// The encoding the name was decoded with (`ASCII`, `UTF-8`, `Shift_JIS`, `IBM437`, ...).
    pub encoding: &'static str,
    /// A folder entry (the name ends with a separator).
    pub dir: bool,
}

impl MemberName {
    /// The components joined with `/`.
    pub fn path(&self) -> String {
        self.components.join("/")
    }
}

/// Why a member name is refused (SPEC §10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NameRefused {
    /// It starts with a separator or a drive letter.
    #[error("the name is absolute")]
    Absolute,
    /// It has a `..` component.
    #[error("the name has a `..` component")]
    Parent,
    /// It holds a NUL character.
    #[error("the name holds a NUL character")]
    Nul,
    /// Nothing is left of it.
    #[error("the name is empty")]
    Empty,
}

/// A refused member: its raw bytes, the name as best decoded (for the message) and the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The raw bytes.
    pub raw: Vec<u8>,
    /// The decoded name, for the message.
    pub shown: String,
    /// Why.
    pub reason: NameRefused,
}

/// The names of an archive's members, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveNames {
    /// The encoding of the names without the UTF-8 flag (`ASCII` when there are none or all are ASCII).
    pub legacy: &'static str,
    /// One element per member.
    pub names: Vec<Result<MemberName, Refused>>,
}

const ASCII: &str = "ASCII";
const UTF8: &str = "UTF-8";
const CP437: &str = "IBM437";

/// Decodes the names of an archive's members.
pub fn decode_names(names: &[RawName<'_>]) -> ArchiveNames {
    let flagged_ok = |n: &RawName<'_>| n.utf8 && std::str::from_utf8(n.raw).is_ok();
    let legacy: Vec<&[u8]> = names.iter().filter(|n| !flagged_ok(n)).map(|n| n.raw).collect();
    let enc = legacy_encoding(&legacy);
    let names = names
        .iter()
        .map(|n| {
            let (text, encoding) = if flagged_ok(n) {
                (std::str::from_utf8(n.raw).unwrap_or_default().to_owned(), if n.raw.is_ascii() { ASCII } else { UTF8 })
            } else {
                (decode_with(enc, n.raw), if n.raw.is_ascii() { ASCII } else { enc.name() })
            };
            split(n.raw, &text, encoding)
        })
        .collect();
    ArchiveNames { legacy: enc.name(), names }
}

/// The encoding chosen for names without the flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Legacy {
    Ascii,
    Utf8,
    Other(&'static Encoding),
    Cp437,
}

impl Legacy {
    fn name(self) -> &'static str {
        match self {
            Legacy::Ascii => ASCII,
            Legacy::Utf8 => UTF8,
            Legacy::Other(e) => e.name(),
            Legacy::Cp437 => CP437,
        }
    }
}

fn legacy_encoding(names: &[&[u8]]) -> Legacy {
    if names.iter().all(|n| n.is_ascii()) {
        return Legacy::Ascii;
    }
    if names.iter().all(|n| std::str::from_utf8(n).is_ok()) {
        return Legacy::Utf8;
    }
    let clean =
        |e: &'static Encoding| names.iter().all(|n| e.decode_without_bom_handling_and_without_replacement(n).is_some());
    if names.iter().any(|n| crate::text::sjis_double_byte(n)) && clean(SHIFT_JIS) {
        return Legacy::Other(SHIFT_JIS);
    }
    let mut det = EncodingDetector::new(Iso2022JpDetection::Deny);
    for n in names.iter().filter(|n| !n.is_ascii()) {
        det.feed(n, false);
        det.feed(b"\n", false);
    }
    det.feed(b"", true);
    let guess = det.guess(None, Utf8Detection::Deny);
    if [GBK, BIG5, EUC_KR, EUC_JP, SHIFT_JIS].contains(&guess) && clean(guess) {
        return Legacy::Other(guess);
    }
    Legacy::Cp437
}

fn decode_with(enc: Legacy, raw: &[u8]) -> String {
    match enc {
        Legacy::Ascii | Legacy::Utf8 => String::from_utf8_lossy(raw).into_owned(),
        Legacy::Other(e) => e.decode_without_bom_handling(raw).0.into_owned(),
        Legacy::Cp437 => raw.iter().map(|&b| cp437(b)).collect(),
    }
}

/// CP437 (the original IBM PC code page, which the ZIP format names as its default).
pub fn cp437(b: u8) -> char {
    const HIGH: [char; 128] = [
        'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ', 'ô', 'ö', 'ò',
        'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½',
        '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴',
        '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫',
        '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ',
        'ε', '∩', '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{a0}',
    ];
    if b < 0x80 { char::from(b) } else { HIGH[usize::from(b - 0x80)] }
}

fn split(raw: &[u8], text: &str, encoding: &'static str) -> Result<MemberName, Refused> {
    let refuse = |reason| Err(Refused { raw: raw.to_vec(), shown: text.to_owned(), reason });
    if text.contains('\0') {
        return refuse(NameRefused::Nul);
    }
    let b = text.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    if b.first().is_some_and(|&c| sep(c)) || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
        return refuse(NameRefused::Absolute);
    }
    let mut components = Vec::new();
    for c in text.split(['/', '\\']) {
        match c {
            ".." => return refuse(NameRefused::Parent),
            "" | "." => {}
            c => components.push(c.to_owned()),
        }
    }
    if components.is_empty() {
        return refuse(NameRefused::Empty);
    }
    Ok(MemberName { raw: raw.to_vec(), components, encoding, dir: b.last().is_some_and(|&c| sep(c)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(raw: &[u8], utf8: bool) -> Result<MemberName, Refused> {
        decode_names(&[RawName { raw, utf8 }]).names.remove(0)
    }

    #[test]
    fn cp437_table() {
        assert_eq!(cp437(0x41), 'A');
        assert_eq!(cp437(0x82), 'é');
        assert_eq!(cp437(0xE1), 'ß');
        assert_eq!(cp437(0xFF), '\u{a0}');
        assert_eq!(one(b"Caf\x82.flac", false).unwrap().components, ["Café.flac"]);
    }

    #[test]
    fn encodings() {
        // 東方 in Shift_JIS, without the flag.
        let n = one(b"\x93\x8c\x95\xfb/01.flac", false).unwrap();
        assert_eq!((n.path(), n.encoding), ("東方/01.flac".to_owned(), "Shift_JIS"));
        let n = one("東方/01.flac".as_bytes(), false).unwrap();
        assert_eq!((n.path(), n.encoding), ("東方/01.flac".to_owned(), "UTF-8"));
        let n = one("東方/01.flac".as_bytes(), true).unwrap();
        assert_eq!(n.encoding, "UTF-8");
        // A flagged name that is not UTF-8 is decoded with the others.
        let a =
            decode_names(&[RawName { raw: b"\x93\x8c\x95\xfb.log", utf8: true }, RawName { raw: b"a", utf8: false }]);
        assert_eq!(a.legacy, "Shift_JIS");
        assert_eq!(a.names[0].as_ref().unwrap().path(), "東方.log");
    }

    #[test]
    fn refused() {
        for (raw, why) in [
            (&b"/etc/passwd"[..], NameRefused::Absolute),
            (b"\\x", NameRefused::Absolute),
            (b"C:\\x", NameRefused::Absolute),
            (b"a/../../x", NameRefused::Parent),
            (b"a\\..\\x", NameRefused::Parent),
            (b"a\0b", NameRefused::Nul),
            (b"./", NameRefused::Empty),
        ] {
            assert_eq!(one(raw, false).unwrap_err().reason, why, "{raw:?}");
        }
        let n = one(b"a\\b//./c/", false).unwrap();
        assert_eq!((n.path(), n.dir), ("a/b/c".to_owned(), true));
        // 0x5C as a Shift_JIS trail byte (ソ = 83 5C) is not a separator.
        let n = one(b"\x83\x5c.flac", false).unwrap();
        assert_eq!(n.components, ["ソ.flac"]);
    }
}
