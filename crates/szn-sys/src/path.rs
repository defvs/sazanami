//! Local paths: canonical forms, file names as bytes, and record paths (SPEC §10: UTF-8, `/` separators) placed in
//! local folders.

use std::ffi::OsStr;
#[cfg(windows)]
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// `path` made absolute with symbolic links resolved (`std::fs::canonicalize`). On Windows, without the `\\?\`
/// prefix whenever the path is valid without it, so it reads as the user wrote it and other programs take it. A path
/// in a user folder goes through [`crate::vfs::canonical`].
pub fn canonical(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    crate::vfs::canonical(path.as_ref())
}

/// A path as bytes, losslessly: on Unix its bytes; on Windows its UTF-16 as WTF-8 (UTF-8, with an unpaired
/// surrogate as its 3-byte form).
pub fn to_bytes(s: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        s.as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut out = Vec::with_capacity(s.len());
        for c in char::decode_utf16(s.encode_wide()) {
            match c {
                Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                Err(e) => {
                    let u = u32::from(e.unpaired_surrogate());
                    out.extend_from_slice(&[
                        0xe0 | (u >> 12) as u8,
                        0x80 | (u >> 6 & 0x3f) as u8,
                        0x80 | (u & 0x3f) as u8,
                    ]);
                }
            }
        }
        out
    }
}

/// The path [`to_bytes`] gave these bytes for. On Windows, bytes that are not WTF-8 become U+FFFD.
pub fn from_bytes(b: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(b))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        if let Ok(s) = std::str::from_utf8(b) {
            return PathBuf::from(s);
        }
        PathBuf::from(OsString::from_wide(&wtf8_to_utf16(b)))
    }
}

/// UTF-16 of WTF-8 bytes (generalised UTF-8, surrogates allowed); a byte that starts no valid sequence is U+FFFD.
#[cfg_attr(not(windows), allow(dead_code))]
fn wtf8_to_utf16(b: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let lead = b[i];
        let (len, min, init) = match lead {
            0x00..=0x7f => (1, 0, u32::from(lead)),
            0xc0..=0xdf => (2, 0x80, u32::from(lead & 0x1f)),
            0xe0..=0xef => (3, 0x800, u32::from(lead & 0x0f)),
            0xf0..=0xf4 => (4, 0x1_0000, u32::from(lead & 0x07)),
            _ => (0, 0, 0),
        };
        let cont = b.get(i + 1..i + len.max(1)).filter(|c| len > 0 && c.iter().all(|&c| c & 0xc0 == 0x80));
        let cp = cont.map(|c| c.iter().fold(init, |cp, &c| cp << 6 | u32::from(c & 0x3f)));
        match cp.filter(|&cp| cp >= min && cp <= 0x10_ffff) {
            Some(cp) if cp >= 0x1_0000 => {
                let c = cp - 0x1_0000;
                out.extend([0xd800 | (c >> 10) as u16, 0xdc00 | (c & 0x3ff) as u16]);
                i += len;
            }
            Some(cp) => {
                out.push(cp as u16);
                i += len;
            }
            None => {
                out.push(0xfffd);
                i += 1;
            }
        }
    }
    out
}

/// `base` with a record path (`/` separators) below it, one component at a time, so that on Windows the result has
/// `\` separators only (a `\\?\` path takes no `/`).
pub fn join_rel(base: &Path, rel: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    for c in rel.split('/').filter(|c| !c.is_empty()) {
        p.push(c);
    }
    p
}

/// The record form of a relative local path: its components joined by `/`. `None` when a component is not
/// Unicode, or the path is not a plain relative one.
pub fn rel_string(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(n) => parts.push(n.to_str()?),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_round_trip() {
        for s in ["", "a/b", "東方/01. 曲.flac", "x y"] {
            assert_eq!(from_bytes(&to_bytes(OsStr::new(s))), PathBuf::from(s));
            assert_eq!(to_bytes(OsStr::new(s)), s.as_bytes(), "Unicode names are their UTF-8 bytes everywhere");
        }
    }

    #[cfg(windows)]
    #[test]
    fn unpaired_surrogates() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let w = [b'a' as u16, 0xd800, b'b' as u16, 0xdfff, 0xd83c, 0xdfb5];
        let s = OsString::from_wide(&w);
        let b = to_bytes(&s);
        assert_eq!(b, [b'a', 0xed, 0xa0, 0x80, b'b', 0xed, 0xbf, 0xbf, 0xf0, 0x9f, 0x8e, 0xb5]);
        assert_eq!(from_bytes(&b).as_os_str().encode_wide().collect::<Vec<_>>(), w);
    }

    #[test]
    fn wtf8() {
        assert_eq!(wtf8_to_utf16(b"ab"), [0x61, 0x62]);
        assert_eq!(wtf8_to_utf16(&[0xed, 0xa0, 0x80]), [0xd800]);
        assert_eq!(wtf8_to_utf16("é🎵".as_bytes()), "é🎵".encode_utf16().collect::<Vec<_>>());
        assert_eq!(wtf8_to_utf16(&[0xff, b'a']), [0xfffd, 0x61]);
        assert_eq!(wtf8_to_utf16(&[0xc0, 0x80]), [0xfffd, 0xfffd], "overlong");
        assert_eq!(wtf8_to_utf16(&[0xe3, 0x81]), [0xfffd, 0xfffd], "cut short");
    }

    #[test]
    fn record_paths() {
        let base = Path::new("base");
        let j = join_rel(base, "Scans/Back.jpg");
        assert_eq!(j, base.join("Scans").join("Back.jpg"));
        assert_eq!(j.components().count(), 3);
        assert_eq!(rel_string(&Path::new("Scans").join("Back.jpg")).as_deref(), Some("Scans/Back.jpg"));
        assert_eq!(rel_string(Path::new("a.flac")).as_deref(), Some("a.flac"));
        assert_eq!(rel_string(&Path::new("..").join("a")), None);
    }
}
