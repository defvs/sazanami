//! Whether rewriting the ID3v2 tag of a WAV or AIFF file keeps every frame outside the edited names (SPEC §12).
//! lofty reads a tag into its own frame types and writes it anew as ID3v2.4; here the raw frames of the old tags and
//! of the new ones are read without lofty and compared. A frame is kept when the new tags hold one with the same
//! ID3v2.4 ID, group, encryption method and data, once what carries no data is set aside: text encodings, a
//! terminating NUL, unsynchronisation, compression, the data length indicator, the status flags, the extended
//! header and padding; a POPM play counter counts by its value. ID3v2.3's TYER, TDAT and TIME count as the one
//! TDRC lofty makes of them.

use std::borrow::Cow;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::ZlibDecoder;
use lofty::id3::v2::upgrade_v3;
use szn_model::{FileRef, Result};

use crate::decode::Kind;
use crate::source;
use crate::tags::id3_mapped;

/// Why a file whose ID3v2 tag would lose frames takes no tags.
pub(super) const LOST: &str = "This file's ID3v2 tag has frames that would be lost.";

/// The data of each `ID3 ` or `id3 ` chunk of a WAV or AIFF file. The chunks are walked to the end of the file,
/// past the length its RIFF or FORM header gives.
pub(super) fn tags_of(kind: Kind, file: &FileRef) -> Result<Vec<Vec<u8>>> {
    match source::open_seekable(file)? {
        Some((mut r, _)) => Ok(walk(kind, &mut r, |r, n| r.seek(SeekFrom::Current(n)).map(drop))?),
        // A deflated ZIP member is inflated as far as its end.
        None => source::read_with(file, |r| {
            Ok(walk(kind, r, |r, n| {
                let n = n as u64;
                if io::copy(&mut r.take(n), &mut io::sink())? < n {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Ok(())
            })?)
        }),
    }
}

fn walk<R: Read + ?Sized>(
    kind: Kind,
    r: &mut R,
    skip: impl Fn(&mut R, i64) -> io::Result<()>,
) -> io::Result<Vec<Vec<u8>>> {
    let little = kind == Kind::Wav;
    let mut out = Vec::new();
    let mut head = [0u8; 12];
    if !fill(r, &mut head)? {
        return Ok(out);
    }
    loop {
        let mut h = [0u8; 8];
        if !fill(r, &mut h)? {
            break;
        }
        let n = [h[4], h[5], h[6], h[7]];
        let size = i64::from(if little { u32::from_le_bytes(n) } else { u32::from_be_bytes(n) });
        if matches!(&h[..4], b"ID3 " | b"id3 ") {
            let mut data = Vec::new();
            (&mut *r).take(size as u64).read_to_end(&mut data)?;
            let whole = data.len() as i64 == size;
            out.push(data);
            if !whole {
                break;
            }
            if size & 1 == 1 && skip(r, 1).is_err() {
                break;
            }
        } else if skip(r, size + (size & 1)).is_err() {
            break;
        }
    }
    Ok(out)
}

/// Fills `buf`; `false` at the end of the stream (a part filled is the end too).
fn fill<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => return Ok(false),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// What lofty would lose of the ID3v2 tags `tags` of a `kind` file, written anew as [`super::write`] does with no
/// name edited, in a small file of that format holding nothing else: the IDs of the frames lost.
pub(super) fn trial(kind: Kind, tags: &[Vec<u8>]) -> Result<Vec<String>> {
    let dir = tempfile::tempdir()?;
    let ext = if kind == Kind::Wav { "wav" } else { "aiff" };
    let (path, out) = (dir.path().join(format!("trial.{ext}")), dir.path().join(format!("written.{ext}")));
    // In the system's temporary folder (the node's own on Android, `TMPDIR`).
    #[allow(clippy::disallowed_methods)]
    std::fs::write(&path, small(kind, tags))?;
    super::iff::write(kind, &path, &out, &[])?;
    Ok(lost(tags, &tags_at(kind, &out)?, &[]))
}

/// Whether these tags written anew keep every frame (and none, trivially); a tag lofty cannot read or write through
/// does not.
pub(super) fn keeps(kind: Kind, tags: &[Vec<u8>]) -> bool {
    tags.is_empty() || trial(kind, tags).is_ok_and(|lost| lost.is_empty())
}

/// [`tags_of`] for a local file.
pub(super) fn tags_at(kind: Kind, path: &Path) -> Result<Vec<Vec<u8>>> {
    let mut f = szn_sys::vfs::open(path)?;
    Ok(walk(kind, &mut f, |f, n| f.seek(SeekFrom::Current(n)).map(drop))?)
}

/// A WAV or AIFF file with no audio, the given ID3v2 tags as its only tags.
fn small(kind: Kind, tags: &[Vec<u8>]) -> Vec<u8> {
    let wav = kind == Kind::Wav;
    let mut chunks: Vec<(&[u8; 4], Vec<u8>)> = if wav {
        // PCM, 2 channels, 44100 Hz, 16 bits.
        vec![(b"fmt ", vec![1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0]), (b"data", Vec::new())]
    } else {
        let comm = vec![0, 2, 0, 0, 0, 0, 0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0];
        vec![(b"COMM", comm), (b"SSND", vec![0; 8])]
    };
    chunks.extend(tags.iter().map(|t| (b"ID3 ", t.clone())));
    let mut body = if wav { b"WAVE".to_vec() } else { b"AIFF".to_vec() };
    let size = |n: usize| if wav { (n as u32).to_le_bytes() } else { (n as u32).to_be_bytes() };
    for (id, data) in chunks {
        body.extend(id);
        body.extend(size(data.len()));
        body.extend(&data);
        if data.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut out = if wav { b"RIFF".to_vec() } else { b"FORM".to_vec() };
    out.extend(size(body.len()));
    out.extend(body);
    out
}

/// The IDs of the frames of the tags `old` that the tags `new` lack, leaving out the frames of the names in
/// `edited` (upper case). A tag that cannot be read through counts as lost: lofty would not keep it whole either.
pub(super) fn lost(old: &[Vec<u8>], new: &[Vec<u8>], edited: &[String]) -> Vec<String> {
    let read = |tags: &[Vec<u8>]| -> std::result::Result<Vec<Item>, String> {
        let mut out = Vec::new();
        for t in tags {
            out.extend(items(t)?);
        }
        out.retain(|i| i.name.as_ref().is_none_or(|n| !edited.contains(n)));
        Ok(out)
    };
    let (old, mut new) = match (read(old), read(new)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(e), _) => return vec![format!("the old tag ({e})")],
        (_, Err(e)) => return vec![format!("the new tag ({e})")],
    };
    let mut out = Vec::new();
    for i in old {
        match new.iter().position(|n| *n == i) {
            Some(p) => {
                new.swap_remove(p);
            }
            None => out.push(i.id),
        }
    }
    out
}

/// One frame as compared.
#[derive(Debug, PartialEq, Eq)]
struct Item {
    /// Its ID3v2.4 ID.
    id: String,
    /// The name it is edited under (as `crate::tags::id3_name` gives it), if any.
    name: Option<String>,
    /// Its group identifier.
    group: Option<u8>,
    /// Its encryption method (its data is then as stored).
    method: Option<u8>,
    /// Its data, text decoded.
    data: Vec<u8>,
}

fn synchsafe(b: &[u8]) -> usize {
    b.iter().fold(0, |n, &x| (n << 7) | usize::from(x & 0x7F))
}

fn be32(b: &[u8]) -> usize {
    b.iter().fold(0, |n, &x| (n << 8) | usize::from(x))
}

/// Undoes unsynchronisation: `FF 00` becomes `FF`.
pub(super) fn resync(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut after_ff = false;
    for &x in b {
        if !(after_ff && x == 0) {
            out.push(x);
        }
        after_ff = x == 0xFF;
    }
    out
}

/// The frames of an ID3v2.3 or ID3v2.4 tag; `Err` when it cannot be read through.
fn items(tag: &[u8]) -> std::result::Result<Vec<Item>, String> {
    if tag.len() < 10 || &tag[..3] != b"ID3" {
        return Err("no ID3v2 header".into());
    }
    let (major, flags) = (tag[3], tag[5]);
    if !(3..=4).contains(&major) {
        return Err(format!("ID3v2.{major} is not read here"));
    }
    let body = tag.get(10..10 + synchsafe(&tag[6..10])).ok_or("the tag is cut short")?;
    // ID3v2.3 unsynchronises the whole tag, ID3v2.4 each frame.
    let body = if major == 3 && flags & 0x80 != 0 { Cow::Owned(resync(body)) } else { Cow::Borrowed(body) };
    let mut pos = 0;
    if flags & 0x40 != 0 {
        let n = body.get(..4).ok_or("the extended header is cut short")?;
        pos = if major == 3 { 4 + be32(n) } else { synchsafe(n) };
    }
    let mut out = Vec::new();
    // What the frames may inflate to, all told.
    let mut budget = super::inflate::limit(tag.len());
    while let Some(h) = body.get(pos..pos + 10) {
        // Padding, or bytes that are no frame: the end of the frames.
        if !h[..4].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            break;
        }
        let id = String::from_utf8_lossy(&h[..4]).into_owned();
        let size = if major == 4 { synchsafe(&h[4..8]) } else { be32(&h[4..8]) };
        let content = body.get(pos + 10..pos + 10 + size).ok_or_else(|| format!("{id} overruns the tag"))?;
        pos += 10 + size;
        // An empty frame holds nothing to keep.
        if size > 0 {
            out.extend(frame(major, flags & 0x80 != 0, id, [h[8], h[9]], content, &mut budget)?);
        }
    }
    if major == 3 {
        fold_date(&mut out);
    }
    Ok(out)
}

/// One frame from its header's ID and flags and the bytes after the header; what it inflates to is taken from
/// `budget`.
fn frame(
    major: u8,
    tag_unsync: bool,
    id: String,
    flags: [u8; 2],
    content: &[u8],
    budget: &mut u64,
) -> std::result::Result<Option<Item>, String> {
    let f = flags[1];
    let mut c = content;
    let mut take = |n: usize| match c.split_at_checked(n) {
        Some((a, b)) => {
            c = b;
            Ok(a)
        }
        None => Err(format!("{id}'s header is cut short")),
    };
    let (mut group, mut method) = (None, None);
    // The bytes the format flags add come in the order of the flags.
    let (compressed, unsync) = if major == 4 {
        if f & 0x40 != 0 {
            group = Some(take(1)?[0]);
        }
        if f & 0x04 != 0 {
            method = Some(take(1)?[0]);
        }
        if f & 0x01 != 0 {
            take(4)?;
        }
        (f & 0x08 != 0, tag_unsync || f & 0x02 != 0)
    } else {
        if f & 0x80 != 0 {
            take(4)?;
        }
        if f & 0x40 != 0 {
            method = Some(take(1)?[0]);
        }
        if f & 0x20 != 0 {
            group = Some(take(1)?[0]);
        }
        (f & 0x80 != 0, false)
    };
    let mut data = if unsync { Cow::Owned(resync(c)) } else { Cow::Borrowed(c) };
    let id = if major == 3 { upgrade_v3(&id).map_or(id, str::to_owned) } else { id };
    if method.is_some() {
        return Ok(Some(Item { id, name: None, group, method, data: data.into_owned() }));
    }
    if compressed {
        // Within the bounds lofty is held to (`super::inflate`): past them, the tag counts as lost.
        let most = super::inflate::limit(content.len()).min(*budget);
        let mut out = Vec::new();
        let read = ZlibDecoder::new(&data[..]).take(most + 1).read_to_end(&mut out);
        read.map_err(|e| format!("{id} does not inflate: {e}"))?;
        if out.len() as u64 > most {
            return Err(format!("{id} inflates past the bound on compressed frames"));
        }
        *budget -= out.len() as u64;
        data = Cow::Owned(out);
    }
    Ok(content_item(id, group, &data))
}

/// A frame's data decoded as its ID says, or as stored when it is not as its ID says; `None` for a text frame with
/// no text.
fn content_item(id: String, group: Option<u8>, d: &[u8]) -> Option<Item> {
    let (name, data) = match decode(&id, d) {
        Some(Decoded::NoText) => return None,
        Some(Decoded::Data(name, data)) => (name, data),
        None => (None, d.to_vec()),
    };
    Some(Item { id, name, group, method: None, data })
}

enum Decoded {
    NoText,
    /// The name the frame is edited under, and its data: text as UTF-8, strings apart by NUL.
    Data(Option<String>, Vec<u8>),
}

fn decode(id: &str, d: &[u8]) -> Option<Decoded> {
    let text = |name: Option<String>, v: Vec<String>| {
        if v.is_empty() { Decoded::NoText } else { Decoded::Data(name, v.join("\0").into_bytes()) }
    };
    if id.starts_with('W') && id != "WXXX" {
        return Some(text(Some(id3_mapped(id)), strings(0, d)));
    }
    if id == "POPM" {
        // Its play counter is a number of any width, none meaning 0.
        let (email, rest) = latin1(d);
        let (&rating, counter) = rest.split_first()?;
        let start = counter.iter().position(|&x| x != 0).unwrap_or(counter.len());
        return Some(Decoded::Data(None, [email.as_bytes(), &[rating], &counter[start..]].join(&0)));
    }
    let (&enc, rest) = d.split_first()?;
    if enc > 3 {
        return None;
    }
    let fields = |v: &[&[u8]]| v.join(&0);
    Some(match id {
        "TXXX" => {
            let mut v = strings(enc, rest);
            let desc = if v.is_empty() { String::new() } else { v.remove(0) };
            Decoded::Data(Some(desc.to_uppercase()), fields(&[desc.as_bytes(), v.join("\0").as_bytes()]))
        }
        "TIPL" | "TMCL" => text(None, strings(enc, rest)),
        t if t.starts_with('T') || ["GRP1", "MVNM", "MVIN", "WFED"].contains(&t) => {
            text(Some(id3_mapped(t)), strings(enc, rest))
        }
        "WXXX" => {
            let (desc, url) = string(enc, rest);
            Decoded::Data(None, fields(&[desc.as_bytes(), trim_nul(url)]))
        }
        "COMM" | "USLT" | "USER" => {
            let (lang, rest) = rest.split_at_checked(3)?;
            let name = (id != "USER").then(|| id3_mapped(id));
            Decoded::Data(name, fields(&[lang, strings(enc, rest).join("\0").as_bytes()]))
        }
        "APIC" => {
            let (mime, rest) = latin1(rest);
            let (&kind, rest) = rest.split_first()?;
            let (desc, data) = string(enc, rest);
            let mime = mime.to_ascii_lowercase().replace("image/jpg", "image/jpeg");
            Decoded::Data(None, fields(&[mime.as_bytes(), &[kind], desc.as_bytes(), data]))
        }
        "GEOB" => {
            let (mime, rest) = latin1(rest);
            let (file, rest) = string(enc, rest);
            let (desc, data) = string(enc, rest);
            Decoded::Data(None, fields(&[mime.as_bytes(), file.as_bytes(), desc.as_bytes(), data]))
        }
        "SYLT" => {
            // Language, time stamp format, content type, description, then each text and its time.
            let (head, rest) = rest.split_at_checked(5)?;
            let (desc, mut rest) = string(enc, rest);
            let mut out = fields(&[head, desc.as_bytes(), b""]);
            while !rest.is_empty() {
                let (text, after) = string(enc, rest);
                let (time, after) = after.split_at_checked(4)?;
                out.extend(fields(&[text.as_bytes(), time]));
                rest = after;
            }
            Decoded::Data(None, out)
        }
        _ => return None,
    })
}

/// `b` without the NULs at its end.
fn trim_nul(b: &[u8]) -> &[u8] {
    let n = b.iter().rposition(|&x| x != 0).map_or(0, |p| p + 1);
    &b[..n]
}

/// A Latin-1 string ended by a NUL (or by the end), and what follows.
fn latin1(b: &[u8]) -> (String, &[u8]) {
    let end = b.iter().position(|&x| x == 0);
    let s = b[..end.unwrap_or(b.len())].iter().map(|&x| char::from(x)).collect();
    (s, end.map_or(&[][..], |e| &b[e + 1..]))
}

/// A string in the text encoding `enc` (0 Latin-1, 1 UTF-16 with a byte order mark, 2 UTF-16BE, 3 UTF-8) ended by
/// a NUL (or by the end), and what follows.
fn string(enc: u8, b: &[u8]) -> (String, &[u8]) {
    if enc == 1 || enc == 2 {
        let end = b.as_chunks::<2>().0.iter().position(|u| *u == [0, 0]).map(|i| i * 2);
        let s = &b[..end.unwrap_or(b.len() & !1)];
        let (little, s) = match s {
            [0xFF, 0xFE, rest @ ..] if enc == 1 => (true, rest),
            [0xFE, 0xFF, rest @ ..] if enc == 1 => (false, rest),
            _ => (false, s),
        };
        let units: Vec<u16> = s
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&u| if little { u16::from_le_bytes(u) } else { u16::from_be_bytes(u) })
            .collect();
        return (String::from_utf16_lossy(&units), end.map_or(&[][..], |e| &b[e + 2..]));
    }
    if enc == 0 {
        return latin1(b);
    }
    let end = b.iter().position(|&x| x == 0);
    let s = String::from_utf8_lossy(&b[..end.unwrap_or(b.len())]).into_owned();
    (s, end.map_or(&[][..], |e| &b[e + 1..]))
}

/// The strings of a text frame, apart by NUL, without empty ones at the end (a terminating NUL).
fn strings(enc: u8, mut b: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let (s, rest) = string(enc, b);
        out.push(s);
        b = rest;
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// ID3v2.3's date as lofty reads it: TYER (upgraded to TDRC), with the first TDAT (DDMM) and then the first TIME
/// (HHMM) when they are 4 digits, becomes one TDRC `YYYY-MM-DDTHH:MM`; a TDAT or TIME that is not used stays.
fn fold_date(items: &mut Vec<Item>) {
    let digits = |i: &Item| i.data.len() == 4 && i.data.iter().all(u8::is_ascii_digit);
    let Some(y) = items.iter().position(|i| i.id == "TDRC") else { return };
    if !digits(&items[y]) {
        return;
    }
    let Some(d) = items.iter().position(|i| i.id == "TDAT").filter(|&d| digits(&items[d])) else { return };
    let (dd, mm) = items[d].data.split_at(2);
    let mut date = [&items[y].data[..], &b"-"[..], mm, &b"-"[..], dd].concat();
    let mut used = vec![d];
    if let Some(t) = items.iter().position(|i| i.id == "TIME").filter(|&t| digits(&items[t])) {
        let (hh, mi) = items[t].data.split_at(2);
        date.extend([&b"T"[..], hh, &b":"[..], mi].concat());
        used.push(t);
    }
    items[y].data = date;
    used.sort_unstable();
    for i in used.into_iter().rev() {
        items.remove(i);
    }
}

#[cfg(test)]
mod tests;
