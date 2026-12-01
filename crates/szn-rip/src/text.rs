//! Decoding the text files of a rip (logs, cues, playlists) to UTF-8. The original bytes are what the release stores;
//! the decoded text is only for parsing and for the import review.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE};

/// A text file decoded to UTF-8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    /// The text, without a byte order mark.
    pub text: String,
    /// The encoding used (WHATWG name, such as `UTF-16LE`, `UTF-8`, `Shift_JIS`, `windows-1251`).
    pub encoding: &'static str,
    /// Whether the file began with a byte order mark.
    pub bom: bool,
    /// Whether some bytes were not valid in that encoding (replaced by U+FFFD).
    pub lossy: bool,
}

/// Decodes a text file: byte order mark first (UTF-16LE, UTF-16BE, UTF-8), then UTF-16 without a mark (zero bytes
/// in every other position), then valid UTF-8, then the encoding `chardetng` guesses.
pub fn decode(bytes: &[u8]) -> Decoded {
    if let Some((enc, bom_len)) = Encoding::for_bom(bytes) {
        return with(enc, &bytes[bom_len..], true);
    }
    if let Some(enc) = utf16_without_bom(bytes) {
        return with(enc, bytes, false);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Decoded { text: s.to_owned(), encoding: UTF_8.name(), bom: false, lossy: false };
    }
    let mut det = EncodingDetector::new(Iso2022JpDetection::Deny);
    det.feed(bytes, true);
    with(det.guess(None, Utf8Detection::Deny), bytes, false)
}

/// Decodes as Shift_JIS (CP932) when the bytes are valid Shift_JIS with at least one double-byte character and not
/// valid UTF-8; else as [`decode`]. For cue sheets and playlists made by Japanese software, where a short file gives
/// the detector little to go on. Lone bytes 0xA1 to 0xDF (half-width katakana in Shift_JIS) are more often Latin-1
/// punctuation from a western code page (`·` for `・`), so they alone do not choose Shift_JIS.
pub fn decode_prefer_sjis(bytes: &[u8]) -> Decoded {
    if Encoding::for_bom(bytes).is_none()
        && utf16_without_bom(bytes).is_none()
        && std::str::from_utf8(bytes).is_err()
        && sjis_double_byte(bytes)
    {
        let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(bytes);
        if !had_errors {
            return Decoded { text: text.into_owned(), encoding: SHIFT_JIS.name(), bom: false, lossy: false };
        }
    }
    decode(bytes)
}

/// Whether the bytes hold a Shift_JIS double-byte sequence (a lead byte 0x81–0x9F or 0xE0–0xFC and a trail byte).
pub(crate) fn sjis_double_byte(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (0x81..=0x9F).contains(&b) || (0xE0..=0xFC).contains(&b) {
            if bytes.get(i + 1).is_some_and(|&t| (0x40..=0xFC).contains(&t) && t != 0x7F) {
                return true;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    false
}

fn with(enc: &'static Encoding, bytes: &[u8], bom: bool) -> Decoded {
    let (text, had_errors) = enc.decode_without_bom_handling(bytes);
    Decoded { text: text.into_owned(), encoding: enc.name(), bom, lossy: had_errors }
}

/// UTF-16 without a byte order mark: at least 8 bytes, an even length, and at least 40% of the bytes in one parity
/// zero while under 5% are in the other. Text with little ASCII (only kana, say) is not recognised; EAC and the cue
/// tools that write UTF-16 write the mark.
fn utf16_without_bom(bytes: &[u8]) -> Option<&'static Encoding> {
    if bytes.len() < 8 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units = bytes.len() / 2;
    let even = bytes.iter().step_by(2).filter(|&&b| b == 0).count();
    let odd = bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
    if odd * 10 >= units * 4 && even * 20 < units {
        Some(UTF_16LE)
    } else if even * 10 >= units * 4 && odd * 20 < units {
        Some(UTF_16BE)
    } else {
        None
    }
}

/// The lines of a text, split on `\n`, `\r\n` or a lone `\r`, without their terminators, with their start offsets.
pub fn lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                out.push((start, &text[start..i]));
                start = i + 1;
            }
            b'\r' => {
                out.push((start, &text[start..i]));
                if b.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < b.len() {
        out.push((start, &text[start..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boms_and_guesses() {
        let le: Vec<u8> =
            [0xFF, 0xFE].into_iter().chain("Exact Audio Copy".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let d = decode(&le);
        assert_eq!((d.text.as_str(), d.encoding, d.bom), ("Exact Audio Copy", "UTF-16LE", true));
        let be: Vec<u8> = "TITLE \"トラック 1\"\r\n".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let d = decode(&be);
        assert_eq!((d.text.as_str(), d.encoding, d.bom), ("TITLE \"トラック 1\"\r\n", "UTF-16BE", false));
        let le: Vec<u8> = "Track  1\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&le).encoding, "UTF-16LE");
        let d = decode(b"\xEF\xBB\xBFTITLE \"x\"");
        assert_eq!((d.text.as_str(), d.encoding, d.bom), ("TITLE \"x\"", "UTF-8", true));
        let (sjis, _, _) = SHIFT_JIS.encode("TITLE \"一曲目のタイトル\"\r\nPERFORMER \"テストサークル\"\r\n");
        let d = decode_prefer_sjis(&sjis);
        assert_eq!(d.encoding, "Shift_JIS");
        assert!(d.text.contains("テストサークル"));
        assert_eq!(decode_prefer_sjis(b"plain").encoding, "UTF-8");
        let d = decode_prefer_sjis(b"FILE \"08 - .......\xb7..... (feat. X).wav\" WAVE\r\nTITLE \"\xb5\"\r\n");
        assert_ne!(d.encoding, "Shift_JIS");
    }

    #[test]
    fn line_split() {
        let t = "a\r\nb\rc\n\nd";
        let l: Vec<&str> = lines(t).into_iter().map(|(_, s)| s).collect();
        assert_eq!(l, ["a", "b", "c", "", "d"]);
        assert_eq!(lines(t)[2].0, 5);
    }
}
