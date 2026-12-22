//! WAV and AIFF files as chunks (SPEC §12): the tags they hold, and copies of them with some tags changed.
//!
//! The chunks are walked as lofty walks them, to the end of the file (past the length its RIFF or FORM header
//! gives): the walk stops at a chunk ID that is not printable ASCII or at a chunk longer than what is left, and the
//! pad byte after an odd-sized chunk is taken unless it is not 0 and the 4 bytes from it make a chunk ID. RIFF INFO
//! items and AIFF text chunks whose text is not UTF-8 are not read, as lofty does not read such INFO items.
//!
//! A copy is written in one pass, the audio and every chunk but the edited tags' copied as they are. RIFF INFO
//! items and AIFF text chunks of the names not edited keep their bytes, those not read included; the ID3v2 tag, when
//! the file has one, is written anew by lofty (ID3v2.4). A WAV file's INFO lists become one where the first was once
//! an item changes, and its ID3v2 chunks one where the first was; a list or chunk that is new goes after the last
//! chunk. A file whose chunks are not all as this writer takes them is left as it is ([`check`]): RF64 and other
//! headers, a file over 4 GiB, a chunk that runs past the end of the file, a header size that does not end with the
//! last chunk, no audio chunk or more than one.

use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use lofty::config::WriteOptions;
use lofty::id3::v2::Id3v2Tag;
use lofty::tag::TagExt;
use szn_model::Result;

use super::native::{Set, id3_insert, id3_plain, id3_remove, info_key};
use super::text;
use crate::decode::Kind;
use crate::tags::{parse_id3_bytes, riff_info_name};
use crate::{enc, unsupported};

/// One chunk as walked.
#[derive(Clone, Debug)]
struct Chunk {
    id: [u8; 4],
    /// Where its header is.
    start: u64,
    /// Its data's size, as its header gives it.
    size: u32,
    /// Where the walk goes on after it (past its pad byte when that is taken).
    end: u64,
}

/// Whether these bytes make a chunk ID: printable ASCII, spaces only at the end.
fn valid_id(id: [u8; 4]) -> bool {
    let mut space = false;
    id.iter().all(|&b| {
        space |= b == b' ';
        (0x20..=0x7E).contains(&b) && (!space || b == b' ')
    })
}

/// Fills `buf` from `pos`; `false` when the stream ends first.
fn read_at<R: Read + Seek + ?Sized>(r: &mut R, pos: u64, buf: &mut [u8]) -> io::Result<bool> {
    r.seek(SeekFrom::Start(pos))?;
    match r.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// The chunks in the `len` bytes of `r` from `at`, walked as lofty walks them; a walk cut short by the end of the
/// stream ends there.
fn walk<R: Read + Seek + ?Sized>(r: &mut R, at: u64, len: u64, little: bool) -> io::Result<Vec<Chunk>> {
    let mut out = Vec::new();
    let (mut pos, mut left) = (at, len);
    while left >= 8 {
        let mut h = [0u8; 8];
        if !read_at(r, pos, &mut h)? {
            break;
        }
        let (id, n) = ([h[0], h[1], h[2], h[3]], [h[4], h[5], h[6], h[7]]);
        let size = if little { u32::from_le_bytes(n) } else { u32::from_be_bytes(n) };
        if !valid_id(id) || u64::from(size) > left {
            break;
        }
        let mut end = pos + 8 + u64::from(size);
        left = (left - 8).saturating_sub(u64::from(size));
        let mut cut = false;
        if size % 2 == 1 && left >= 1 {
            let mut next = [0u8; 4];
            if !read_at(r, end, &mut next[..1])? {
                cut = true;
            } else if next[0] == 0 || left <= 4 || (read_at(r, end + 1, &mut next[1..])? && !valid_id(next)) {
                end += 1;
                left -= 1;
            }
        }
        out.push(Chunk { id, start: pos, size, end });
        if cut {
            break;
        }
        pos = end;
    }
    Ok(out)
}

/// A RIFF INFO item or an AIFF text chunk.
#[derive(Clone, Debug)]
struct Item {
    id: [u8; 4],
    /// The whole chunk: header, data, and its pad byte when it has one.
    bytes: Vec<u8>,
    /// Its text as lofty reads it, when it is UTF-8: without the NULs at its end.
    text: Option<String>,
}

impl Item {
    fn new(id: [u8; 4], data: &[u8], little: bool) -> Item {
        let n = data.len() as u32;
        let mut bytes = id.to_vec();
        bytes.extend(if little { n.to_le_bytes() } else { n.to_be_bytes() });
        bytes.extend(data);
        if data.len() % 2 == 1 {
            bytes.push(0);
        }
        Item { id, bytes, text: text_of(data) }
    }
}

fn text_of(data: &[u8]) -> Option<String> {
    std::str::from_utf8(data).ok().map(|s| s.trim_end_matches('\0').to_owned())
}

/// The Vorbis comment name of an INFO item's ID.
fn info_name(id: [u8; 4]) -> String {
    riff_info_name(&String::from_utf8_lossy(&id))
}

/// The tags of a WAV or AIFF file, as they are in it.
pub(crate) struct Scan {
    little: bool,
    len: u64,
    /// The size the RIFF or FORM header gives.
    size: u32,
    chunks: Vec<Chunk>,
    /// The RIFF INFO items of a WAV file, each with the index of its list.
    info: Vec<(usize, Item)>,
    /// What each INFO list holds after its last item walked whole, with the list's index.
    tails: Vec<(usize, Vec<u8>)>,
    /// The text chunks of an AIFF file (`NAME`, `AUTH`, `(c) `, `ANNO`, `COMT`), each with its index.
    texts: Vec<(usize, Item)>,
    /// The data of each `ID3 ` or `id3 ` chunk, with its index.
    id3: Vec<(usize, Vec<u8>)>,
}

/// Reads the tags of a WAV or AIFF file (`kind`) from `r`, which holds the whole file.
pub(crate) fn scan<R: Read + Seek + ?Sized>(r: &mut R, kind: Kind) -> Result<Scan> {
    let little = kind == Kind::Wav;
    let head = head_of(r)?;
    if check_head(&head, kind).is_err() {
        return Err(enc(format!("tags: this is not a{} file", if little { " RIFF WAV" } else { "n AIFF" })));
    }
    let n = [head[4], head[5], head[6], head[7]];
    let size = if little { u32::from_le_bytes(n) } else { u32::from_be_bytes(n) };
    let len = r.seek(SeekFrom::End(0))?;
    let chunks = walk(r, 12, len.saturating_sub(12), little)?;
    let (info, tails, texts, id3) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut s = Scan { little, len, size, chunks: Vec::new(), info, tails, texts, id3 };
    for (i, c) in chunks.iter().enumerate() {
        let tags = match &c.id {
            b"LIST" => {
                let mut h = [0u8; 12];
                little && c.size >= 4 && read_at(r, c.start, &mut h)? && &h[8..] == b"INFO"
            }
            b"ID3 " | b"id3 " => true,
            b"NAME" | b"AUTH" | b"(c) " | b"ANNO" | b"COMT" => !little,
            _ => false,
        };
        if !tags {
            continue;
        }
        // As much of the chunk as the file holds.
        let mut whole = Vec::new();
        r.seek(SeekFrom::Start(c.start))?;
        (&mut *r).take(c.end - c.start).read_to_end(&mut whole)?;
        let data = &whole[8.min(whole.len())..(c.size as usize).saturating_add(8).min(whole.len())];
        match &c.id {
            b"LIST" => {
                let list = &data[4..];
                let mut done = 0;
                for it in walk(&mut Cursor::new(list), 0, u64::from(c.size) - 4, true)? {
                    if it.end > list.len() as u64 {
                        break;
                    }
                    let (a, b) = (it.start as usize, it.end as usize);
                    let text = text_of(&list[a + 8..a + 8 + it.size as usize]);
                    s.info.push((i, Item { id: it.id, bytes: list[a..b].to_vec(), text }));
                    done = b;
                }
                s.tails.push((i, list[done..].to_vec()));
            }
            b"ID3 " | b"id3 " => s.id3.push((i, data.to_vec())),
            _ => {
                let text = if &c.id == b"COMT" { None } else { text_of(data) };
                s.texts.push((i, Item { id: c.id, bytes: whole, text }));
            }
        }
    }
    s.chunks = chunks;
    Ok(s)
}

/// The first 12 bytes of the file (zeros when it is shorter).
fn head_of<R: Read + Seek + ?Sized>(r: &mut R) -> io::Result<[u8; 12]> {
    let mut head = [0u8; 12];
    Ok(if read_at(r, 0, &mut head)? { head } else { [0; 12] })
}

/// Why tags are not written into a file that starts with `head` (its first 12 bytes), as a plain sentence.
pub(super) fn check_head(head: &[u8], kind: Kind) -> std::result::Result<(), String> {
    let (magic, form) = (head.get(..4), head.get(8..12));
    match kind {
        Kind::Wav if matches!((magic, form), (Some(b"RIFF"), Some(b"WAVE"))) => Ok(()),
        Kind::Wav => Err("Tags are written into RIFF WAV files only, and this one is not.".into()),
        _ if matches!((magic, form), (Some(b"FORM"), Some(b"AIFF" | b"AIFC"))) => Ok(()),
        _ => Err("Tags are written into AIFF files only, and this one is not.".into()),
    }
}

/// Why tags are not written into the WAV or AIFF file (`kind`) that `r` holds, as a plain sentence.
pub(super) fn check<R: Read + Seek + ?Sized>(r: &mut R, kind: Kind) -> Result<std::result::Result<(), String>> {
    Ok(checked(r, kind)?.map(drop))
}

/// [`scan`] for a file the writer takes; why not, as a plain sentence.
fn checked<R: Read + Seek + ?Sized>(r: &mut R, kind: Kind) -> Result<std::result::Result<Scan, String>> {
    if let Err(why) = check_head(&head_of(r)?, kind) {
        return Ok(Err(why));
    }
    let s = scan(r, kind)?;
    Ok(match s.refused() {
        Some(why) => Err(why.into()),
        None => Ok(s),
    })
}

/// Tags are not written into a file of more than 4 GiB.
const TOO_BIG: &str = "Tags are not written into files over 4 GiB.";

impl Scan {
    /// Why a copy of the file with other tags is not written, as a plain sentence: its chunks are not all as the
    /// writer takes them.
    fn refused(&self) -> Option<&'static str> {
        if self.len > u64::from(u32::MAX) + 8 {
            return Some(TOO_BIG);
        }
        let covered = 8 + u64::from(self.size);
        let whole = |c: &Chunk| c.start + 8 + u64::from(c.size);
        let fits = self.chunks.iter().all(|c| whole(c) <= self.len);
        // The header's size ends where the last chunk does, with or without its pad byte.
        let ends = self.chunks.last().is_some_and(|c| covered == c.end || covered == whole(c));
        if !fits || !ends {
            return Some("This file's chunk sizes do not match its length.");
        }
        let audio: &[u8; 4] = if self.little { b"data" } else { b"SSND" };
        if self.chunks.iter().filter(|c| &c.id == audio).count() != 1 {
            return Some("This file does not have exactly one audio chunk.");
        }
        None
    }

    /// The RIFF INFO items read, as (Vorbis comment name, value).
    pub(crate) fn info(&self) -> impl Iterator<Item = (String, &str)> {
        self.info.iter().filter_map(|(_, i)| Some((info_name(i.id), i.text.as_deref()?)))
    }

    /// The AIFF text chunks read, as (Vorbis comment name, value): the first `NAME`, `AUTH` and `(c) ` (TITLE,
    /// ARTIST, COPYRIGHT), then every `ANNO` (COMMENT).
    pub(crate) fn texts(&self) -> Vec<(&'static str, &str)> {
        let first = |id: &[u8; 4]| self.texts.iter().find_map(|(_, i)| i.text.as_deref().filter(|_| &i.id == id));
        let mut out = Vec::new();
        for (id, name) in [(b"NAME", "TITLE"), (b"AUTH", "ARTIST"), (b"(c) ", "COPYRIGHT")] {
            out.extend(first(id).map(|t| (name, t)));
        }
        let notes = self.texts.iter().filter(|(_, i)| &i.id == b"ANNO");
        out.extend(notes.filter_map(|(_, i)| Some(("COMMENT", i.text.as_deref()?))));
        out
    }

    /// The ID3v2 tag of the file as lofty reads it: the frames of each later chunk put into the first chunk's tag.
    pub(crate) fn id3_tag(&self) -> Result<Option<Id3v2Tag>> {
        let mut tag: Option<Id3v2Tag> = None;
        for (_, data) in &self.id3 {
            // lofty takes a chunk too small for a tag header as no tag.
            if data.len() < 10 {
                continue;
            }
            let Some(t) = parse_id3_bytes(data)? else { continue };
            match &mut tag {
                Some(first) => {
                    for f in t {
                        first.insert(f);
                    }
                }
                None => tag = Some(t),
            }
        }
        Ok(tag)
    }
}

/// Where a new text chunk goes: in place of the chunk of that index, or after the last chunk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    At(usize),
    End,
}

/// A file's tags being changed.
struct Edit {
    little: bool,
    info: Vec<Item>,
    info_changed: bool,
    texts: Vec<(Slot, Item)>,
    texts_changed: bool,
    /// Whether the file has INFO items or text chunks lofty reads (or was given some).
    has_list: bool,
    id3: Option<Id3v2Tag>,
}

impl Edit {
    fn new(s: &Scan) -> Result<Edit> {
        let mut id3 = s.id3_tag()?;
        if let Some(t) = &mut id3 {
            id3_plain(t);
        }
        let has_list = if s.little {
            s.info.iter().any(|(_, i)| i.text.is_some())
        } else {
            // A COMT chunk counts when it holds a comment.
            let comt = |i: &Item| &i.id == b"COMT" && i.bytes.get(8..10).is_some_and(|n| n != [0, 0]);
            s.texts.iter().any(|(_, i)| i.text.is_some() || comt(i))
        };
        Ok(Edit {
            little: s.little,
            info: s.info.iter().map(|(_, i)| i.clone()).collect(),
            info_changed: false,
            texts: s.texts.iter().map(|(at, i)| (Slot::At(*at), i.clone())).collect(),
            texts_changed: false,
            has_list,
            id3,
        })
    }

    /// Takes the items of a name out of every tag, and puts its new values into one of them: where the name was,
    /// else the ID3v2 tag, else the INFO list or the text chunks when the name has a place there, else a new ID3v2
    /// tag (SPEC §12).
    fn set(&mut self, spelled: &str, values: &[Vec<u8>]) -> Result<()> {
        let upper = spelled.to_uppercase();
        let removed = match &mut self.id3 {
            Some(t) => id3_remove(t, &upper),
            None => Vec::new(),
        };
        // A name not in the INFO list or text chunks goes there when the file has them and no ID3v2 tag.
        let free = self.id3.is_none() && self.has_list;
        let placed =
            if self.little { self.set_info(&upper, values, free) } else { self.set_text(&upper, values, free) };
        if placed || values.is_empty() {
            return Ok(());
        }
        id3_insert(self.id3.get_or_insert_with(Id3v2Tag::new), spelled, values, &removed)
    }

    /// For a WAV file: takes the INFO items of a name out, and puts its one value into the list when the name was
    /// there, or when it has an INFO key and `free`. Whether it was put there.
    fn set_info(&mut self, upper: &str, values: &[Vec<u8>], free: bool) -> bool {
        let had = self.info.iter().find(|i| i.text.is_some() && info_name(i.id) == upper).map(|i| i.id);
        let n = self.info.len();
        self.info.retain(|i| info_name(i.id) != upper);
        self.info_changed |= self.info.len() != n;
        let key = had.or_else(|| info_key(upper).and_then(|k| k.as_bytes().try_into().ok()));
        let ([value], Some(key)) = (values, key) else { return false };
        if had.is_none() && !free {
            return false;
        }
        self.info.push(Item::new(key, &[text(value).as_bytes(), b"\0"].concat(), true));
        self.info_changed = true;
        self.has_list = true;
        true
    }

    /// For an AIFF file: takes the text chunks of TITLE, ARTIST, COPYRIGHT or COMMENT out, and puts the values into
    /// new ones where the first was, when the name was there or `free` (one value but for COMMENT). Whether they were
    /// put there.
    fn set_text(&mut self, upper: &str, values: &[Vec<u8>], free: bool) -> bool {
        let id = match upper {
            "TITLE" => *b"NAME",
            "ARTIST" => *b"AUTH",
            "COPYRIGHT" => *b"(c) ",
            "COMMENT" => *b"ANNO",
            _ => return false,
        };
        let had = self.texts.iter().any(|(_, i)| i.id == id && i.text.is_some());
        let slot = self.texts.iter().find(|(_, i)| i.id == id).map_or(Slot::End, |(s, _)| *s);
        let n = self.texts.len();
        self.texts.retain(|(_, i)| i.id != id);
        self.texts_changed |= self.texts.len() != n;
        if values.is_empty() || (values.len() > 1 && upper != "COMMENT") || !(had || free) {
            return false;
        }
        self.texts.extend(values.iter().map(|v| (slot, Item::new(id, text(v).as_bytes(), false))));
        self.texts_changed = true;
        self.has_list = true;
        true
    }
}

/// What stands in the copy for the bytes `from..to` of the file: those bytes, or new ones.
struct Piece {
    from: u64,
    to: u64,
    new: Option<Vec<u8>>,
}

/// A chunk of these bytes.
fn chunk(id: [u8; 4], data: &[u8], little: bool) -> Result<Vec<u8>> {
    if u32::try_from(data.len()).is_err() {
        return Err(unsupported(TOO_BIG));
    }
    Ok(Item::new(id, data, little).bytes)
}

/// Writes a copy of the WAV or AIFF file `src` to `dst` (which must not exist yet) with the values of the names in
/// `set` changed; `dst` is flushed to disk. [`szn_model::Error::Unsupported`] (a plain sentence) for a file the writer
/// does not take ([`check`]) or an edit it cannot hold; nothing is written then.
pub(super) fn write(kind: Kind, src: &Path, dst: &Path, set: &Set) -> Result<()> {
    let mut r = BufReader::with_capacity(1 << 16, szn_sys::vfs::open(src)?);
    let s = checked(&mut r, kind)?.map_err(unsupported)?;
    let mut e = Edit::new(&s)?;
    for (spelled, values) in set {
        e.set(spelled, values)?;
    }
    let little = s.little;
    let id3 = match &mut e.id3 {
        Some(t) => {
            // lofty writes no footer in a chunk.
            let mut flags = *t.flags();
            flags.footer = false;
            t.set_flags(flags);
            let mut b = Vec::new();
            t.dump_to(&mut b, WriteOptions::default()).map_err(|e| enc(format!("tags: {e}")))?;
            Some(b)
        }
        None => None,
    };
    let lists: Vec<usize> = s.tails.iter().map(|(i, _)| *i).collect();
    // What follows the items lofty reads stays too.
    let info = if e.info_changed && (!e.info.is_empty() || s.tails.iter().any(|(_, t)| !t.is_empty())) {
        let mut body = b"INFO".to_vec();
        e.info.iter().for_each(|i| body.extend(&i.bytes));
        s.tails.iter().for_each(|(_, t)| body.extend(t));
        Some(chunk(*b"LIST", &body, true)?)
    } else {
        None
    };

    // What is new goes after the last chunk.
    let walked = s.chunks.last().map_or(12, |c| c.end);
    let mut end = Vec::new();
    if lists.is_empty() {
        end.extend(info.clone());
    }
    end.extend(e.texts.iter().filter(|(slot, _)| *slot == Slot::End).map(|(_, t)| t.bytes.clone()));
    if s.id3.is_empty()
        && let Some(tag) = id3.as_ref().filter(|t| !t.is_empty())
    {
        end.push(chunk(*b"ID3 ", tag, little)?);
    }
    let end = (!end.is_empty()).then(|| Piece { from: walked, to: walked, new: Some(end.concat()) });

    let mut out = Vec::new();
    for (i, c) in s.chunks.iter().enumerate() {
        let new = if e.info_changed && lists.contains(&i) {
            Some(if lists.first() == Some(&i) { info.clone().unwrap_or_default() } else { Vec::new() })
        } else if let Some(tag) = id3.as_ref().filter(|_| s.id3.iter().any(|(at, _)| *at == i)) {
            let first = s.id3.first().is_some_and(|(at, _)| *at == i);
            Some(if first && !tag.is_empty() { chunk(c.id, tag, little)? } else { Vec::new() })
        } else if e.texts_changed && s.texts.iter().any(|(at, _)| *at == i) {
            let here = e.texts.iter().filter(|(slot, _)| *slot == Slot::At(i));
            Some(here.flat_map(|(_, t)| t.bytes.iter().copied()).collect())
        } else {
            None
        };
        out.push(Piece { from: c.start, to: c.end, new });
    }
    out.extend(end);
    // The header's size covers every chunk, and the last one's pad byte when it did and that chunk is kept last.
    let body: u64 = out.iter().map(|p| p.new.as_ref().map_or(p.to - p.from, |v| v.len() as u64)).sum();
    let pad_out = if out.last().is_some_and(|p| p.new.is_none()) { walked - 8 - u64::from(s.size) } else { 0 };
    let new = u32::try_from(4 + body - pad_out).map_err(|_| unsupported(TOO_BIG))?;
    // Bytes after the last chunk that are no chunk stay after it, outside the header's size.
    out.push(Piece { from: walked, to: s.len, new: None });

    let mut head = head_of(&mut r)?;
    head[4..8].copy_from_slice(&if little { new.to_le_bytes() } else { new.to_be_bytes() });

    let mut w = super::create(dst)?;
    w.write_all(&head)?;
    for p in out {
        match p.new {
            Some(v) => w.write_all(&v)?,
            None => {
                r.seek(SeekFrom::Start(p.from))?;
                let n = p.to - p.from;
                if io::copy(&mut (&mut r).take(n), &mut w)? != n {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                }
            }
        }
    }
    super::finish(w)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "a test's own temporary folder")]

    use lofty::config::{ParseOptions, ParsingMode};
    use lofty::file::AudioFile;
    use lofty::iff::aiff::AiffFile;
    use lofty::iff::wav::WavFile;

    use super::*;

    /// A chunk as stored, with its pad byte when `pad`.
    fn raw(id: &[u8; 4], data: &[u8], little: bool, pad: bool) -> Vec<u8> {
        let n = data.len() as u32;
        let mut out = id.to_vec();
        out.extend(if little { n.to_le_bytes() } else { n.to_be_bytes() });
        out.extend(data);
        if pad && data.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn c(id: &[u8; 4], data: &[u8], little: bool) -> Vec<u8> {
        raw(id, data, little, true)
    }

    /// A WAV (`little`) or AIFF file of these bytes after its header, whose size covers them and `more` bytes more.
    fn file(little: bool, body: &[u8], more: i64) -> Vec<u8> {
        let n = (4 + body.len() as i64 + more) as u32;
        let mut out = if little { b"RIFF".to_vec() } else { b"FORM".to_vec() };
        out.extend(if little { n.to_le_bytes() } else { n.to_be_bytes() });
        out.extend(if little { b"WAVE" } else { b"AIFF" });
        out.extend(body);
        out
    }

    fn info(items: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = b"INFO".to_vec();
        for (id, v) in items {
            body.extend(c(id, &[*v, b"\0"].concat(), true));
        }
        c(b"LIST", &body, true)
    }

    /// An ID3v2.4 tag of UTF-8 text frames.
    fn id3_of(frames: &[(&[u8; 4], &str)]) -> Vec<u8> {
        let ss = |n: usize| [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
        let mut body = Vec::new();
        for (id, text) in frames {
            body.extend(*id);
            body.extend(ss(1 + text.len()));
            body.extend([0, 0, 3]);
            body.extend(text.as_bytes());
        }
        let mut tag = b"ID3\x04\0\0".to_vec();
        tag.extend(ss(body.len()));
        tag.extend(body);
        tag
    }

    /// An ID3v2.4 tag of one UTF-8 TIT2 frame.
    fn id3(title: &str) -> Vec<u8> {
        id3_of(&[(b"TIT2", title)])
    }

    fn options() -> ParseOptions {
        ParseOptions::new().read_properties(false).parsing_mode(ParsingMode::BestAttempt)
    }

    const FMT: &[u8] = &[1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0];
    const COMM: &[u8] = &[0, 2, 0, 0, 0, 1, 0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0];

    fn scan_of(bytes: &[u8], kind: Kind) -> Scan {
        scan(&mut Cursor::new(bytes), kind).unwrap()
    }

    #[test]
    fn reads_what_lofty_reads() {
        let w = true;
        let wavs = [
            // Items of odd and even length, one not UTF-8; an odd chunk padded.
            [c(b"fmt ", FMT, w), info(&[(b"INAM", b"Joga"), (b"IART", b"Bj\xF6rk"), (b"ICMT", b"x")])].concat(),
            [c(b"fmt ", FMT, w), c(b"data", b"abc", w), c(b"ID3 ", &id3("T"), w), info(&[(b"INAM", b"A")])].concat(),
            // An odd chunk with no pad byte before the next chunk.
            [c(b"fmt ", FMT, w), raw(b"junk", b"abc", w, false), info(&[(b"INAM", b"B")])].concat(),
            // An odd chunk with a pad byte that is not 0.
            [c(b"fmt ", FMT, w), b"junk\x03\0\0\0abc\x01".to_vec(), info(&[(b"INAM", b"C")])].concat(),
            // Two lists and two tags.
            [
                c(b"fmt ", FMT, w),
                info(&[(b"INAM", b"D")]),
                c(b"id3 ", &id3("E"), w),
                info(&[(b"IART", b"F")]),
                c(b"ID3 ", &id3("G"), w),
            ]
            .concat(),
        ];
        for (n, body) in wavs.iter().enumerate() {
            for more in [0, -12] {
                let bytes = file(true, body, more);
                let lofty = WavFile::read_from(&mut Cursor::new(&bytes), options()).unwrap();
                let s = scan_of(&bytes, Kind::Wav);
                let theirs: Vec<(String, String)> = lofty
                    .riff_info()
                    .map(|i| i.into_iter().map(|(k, v)| (riff_info_name(k), v.clone())).collect())
                    .unwrap_or_default();
                let mine: Vec<(String, String)> = s.info().map(|(k, v)| (k, v.to_owned())).collect();
                assert_eq!(mine, theirs, "WAV {n}");
                assert_eq!(s.id3_tag().unwrap().as_ref(), lofty.id3v2(), "WAV {n}");
            }
        }
        let a = false;
        let aiffs = [
            [
                c(b"COMM", COMM, a),
                c(b"NAME", b"Song", a),
                c(b"AUTH", b"Ann", a),
                c(b"ANNO", b"one", a),
                c(b"(c) ", b"2020 X", a),
                c(b"ID3 ", &id3("T"), a),
                c(b"NAME", b"Second", a),
                c(b"ANNO", b"two\0", a),
                c(b"SSND", &[0; 12], a),
            ]
            .concat(),
            [c(b"COMM", COMM, a), raw(b"ANNO", b"odd", a, false), c(b"AUTH", b"Who", a)].concat(),
        ];
        for (n, body) in aiffs.iter().enumerate() {
            let bytes = file(false, body, 0);
            let lofty = AiffFile::read_from(&mut Cursor::new(&bytes), options()).unwrap();
            let s = scan_of(&bytes, Kind::Aiff);
            let mut theirs: Vec<(&str, &str)> = Vec::new();
            if let Some(t) = lofty.text_chunks() {
                theirs.extend(t.name.as_deref().map(|v| ("TITLE", v)));
                theirs.extend(t.author.as_deref().map(|v| ("ARTIST", v)));
                theirs.extend(t.copyright().map(|v| ("COPYRIGHT", v)));
                theirs.extend(t.annotations.iter().flatten().map(|v| ("COMMENT", v.as_str())));
            }
            assert_eq!(s.texts(), theirs, "AIFF {n}");
            assert_eq!(s.id3_tag().unwrap().as_ref(), lofty.id3v2(), "AIFF {n}");
        }
    }

    fn set(edits: &[(&str, &[&str])]) -> Vec<(String, Vec<Vec<u8>>)> {
        edits.iter().map(|(n, vs)| (n.to_string(), vs.iter().map(|v| v.as_bytes().to_vec()).collect())).collect()
    }

    /// `bytes` written to a file and copied with `edits`: the copy's bytes.
    fn copy(bytes: &[u8], kind: Kind, edits: &[(&str, &[&str])]) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, bytes).unwrap();
        write(kind, &src, &dst, &set(edits)).unwrap();
        std::fs::read(&dst).unwrap()
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    fn le32(b: &[u8]) -> u32 {
        u32::from_le_bytes([b[4], b[5], b[6], b[7]])
    }

    #[test]
    fn copy_changes_only_the_names_edited() {
        let w = true;
        let pcm: Vec<u8> = (0..4000u32).map(|i| (i * 7) as u8).collect();
        // A list with an item not UTF-8 and bytes after its last item that are none; trailing bytes outside the size.
        let mut list = b"INFO".to_vec();
        list.extend(c(b"INAM", b"Old\0", w));
        list.extend(c(b"IART", b"Bj\xF6rk\0", w));
        list.extend(b"\x01bad");
        let body = [c(b"fmt ", FMT, w), c(b"LIST", &list, w), raw(b"junk", b"abc", w, false), c(b"data", &pcm, w)];
        let body = body.concat();
        let mut bytes = file(true, &body, 0);
        bytes.extend(b"\0\0trailing");
        let out = copy(&bytes, Kind::Wav, &[("TITLE", &["New"])]);
        let kept: [&[u8]; 5] =
            [b"IART\x06\0\0\0Bj\xF6rk\0", b"\x01bad", b"junk\x03\0\0\0abcdata", &pcm, b"\0\0trailing"];
        for keep in kept {
            assert!(contains(&out, keep), "{:?} is gone", String::from_utf8_lossy(keep));
        }
        assert!(!contains(&out, b"Old"));
        assert_eq!(le32(&out) as usize, out.len() - 8 - 10, "the RIFF size still leaves the trailing bytes out");
        let s = scan_of(&out, Kind::Wav);
        assert_eq!(s.info().collect::<Vec<_>>(), [("TITLE".to_owned(), "New")]);
        assert!(s.id3.is_empty());

        // A name with no INFO key goes into a new ID3v2 tag, after the last chunk; nothing else moves.
        let out = copy(&bytes, Kind::Wav, &[("MOOD", &["calm"])]);
        assert_eq!(&out[8..bytes.len() - 10], &bytes[8..bytes.len() - 10]);
        assert!(out.ends_with(b"\0\0trailing"));
        assert_eq!(le32(&out) as usize, out.len() - 8 - 10);
        let tag = scan_of(&out, Kind::Wav).id3_tag().unwrap().unwrap();
        assert_eq!(tag.len(), 1);
    }

    /// The chunks of a file: their IDs and bytes (header, data, pad byte).
    fn chunks_of(bytes: &[u8], little: bool) -> Vec<([u8; 4], Vec<u8>)> {
        let all = walk(&mut Cursor::new(bytes), 12, bytes.len() as u64 - 12, little).unwrap();
        all.iter().map(|c| (c.id, bytes[c.start as usize..c.end as usize].to_vec())).collect()
    }

    /// Chunks that hold no tag the writer edits keep their bytes, odd ones their pad byte, and their order; a LIST
    /// that is not INFO is one of them.
    #[test]
    fn other_chunks_keep_their_bytes_and_order() {
        let w = true;
        let adtl = c(b"LIST", &[&b"adtl"[..], &c(b"labl", b"\x01\0\0\0Intro\0", w)].concat(), w);
        let body = [
            c(b"fmt ", FMT, w),
            c(b"bext", &[1; 601], w),
            adtl,
            info(&[(b"INAM", b"Odd!")]),
            c(b"cue ", &[2; 28], w),
            c(b"data", &[3; 1000], w),
            c(b"smpl", &[4; 36], w),
        ];
        let bytes = file(true, &body.concat(), 0);
        let out = copy(&bytes, Kind::Wav, &[("TITLE", &["New"]), ("MOOD", &["calm"])]);
        let (old, new) = (chunks_of(&bytes, w), chunks_of(&out, w));
        let ids: Vec<[u8; 4]> = new.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [*b"fmt ", *b"bext", *b"LIST", *b"LIST", *b"cue ", *b"data", *b"smpl", *b"ID3 "]);
        for i in [0, 1, 2, 4, 5, 6] {
            assert_eq!(new[i], old[i], "chunk {i}");
        }
        assert_eq!(new[3].1, info(&[(b"INAM", b"New")]));
        assert_eq!(le32(&out) as usize, out.len() - 8);
        let tag = scan_of(&out, Kind::Wav).id3_tag().unwrap().unwrap();
        assert_eq!(tag.len(), 1);
    }

    /// A header size that leaves out the last chunk's pad byte keeps doing so while that chunk stays last.
    #[test]
    fn header_size_without_the_last_pad_byte() {
        let w = true;
        let body = [c(b"fmt ", FMT, w), info(&[(b"INAM", b"A")]), c(b"data", &[3; 1001], w)].concat();
        let bytes = file(true, &body, -1);
        let out = copy(&bytes, Kind::Wav, &[("TITLE", &["Bee"])]);
        assert_eq!(le32(&out) as usize, out.len() - 8 - 1);
        assert!(out.ends_with(&c(b"data", &[3; 1001], w)));
        // A new chunk after it: the size covers all.
        let out = copy(&bytes, Kind::Wav, &[("MOOD", &["calm"])]);
        assert_eq!(le32(&out) as usize, out.len() - 8);
        assert_eq!(chunks_of(&out, w).last().unwrap().0, *b"ID3 ");
    }

    /// A WAV file with RIFF INFO and an ID3v2 tag: a name in the tag only is written there, by lofty, in the
    /// tag's chunk; the INFO list keeps its bytes. The tag is one written by hand, and one lofty wrote into the file.
    #[test]
    fn wav_with_info_and_id3() {
        let w = true;
        let list = info(&[(b"INAM", b"Joga"), (b"IART", b"Bj\xF6rk")]);
        let tag = id3_of(&[(b"TIT2", "Joga"), (b"TALB", "Post")]);
        let by_hand =
            file(true, &[c(b"fmt ", FMT, w), list.clone(), c(b"data", &[5; 100], w), c(b"id3 ", &tag, w)].concat(), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lofty.wav");
        std::fs::write(&path, file(true, &[c(b"fmt ", FMT, w), list.clone(), c(b"data", &[5; 100], w)].concat(), 0))
            .unwrap();
        parse_id3_bytes(&tag).unwrap().unwrap().save_to_path(&path, WriteOptions::default()).unwrap();
        let by_lofty = std::fs::read(&path).unwrap();
        let ids: Vec<[u8; 4]> = chunks_of(&by_lofty, w).iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [*b"fmt ", *b"LIST", *b"data", *b"ID3 "]);
        for (bytes, id) in [(by_hand, *b"id3 "), (by_lofty, *b"ID3 ")] {
            wav_with_info_and(&bytes, &list, id);
        }
    }

    fn wav_with_info_and(bytes: &[u8], list: &[u8], id: [u8; 4]) {
        let w = true;
        let out = copy(bytes, Kind::Wav, &[("ALBUM", &["Homogenic"]), ("GENRE", &["Pop"])]);
        let new = chunks_of(&out, w);
        assert_eq!(new[1].1, list);
        assert_eq!(new[3].0, id);
        assert_eq!(new[..3], chunks_of(bytes, w)[..3]);
        let lofty = WavFile::read_from(&mut Cursor::new(&out), options()).unwrap();
        let info: Vec<(&str, &str)> = lofty.riff_info().unwrap().into_iter().map(|(k, v)| (&**k, &**v)).collect();
        assert_eq!(info, [("INAM", "Joga")]);
        let t = lofty.id3v2().unwrap();
        let text = |id: &str| t.get_text(&lofty::id3::v2::FrameId::new(id).unwrap()).map(str::to_owned);
        assert_eq!(text("TIT2").as_deref(), Some("Joga"));
        assert_eq!(text("TALB").as_deref(), Some("Homogenic"));
        assert_eq!(text("TCON").as_deref(), Some("Pop"));
    }

    /// AIFF-C: the form type, the FVER and COMM chunks stay; a text chunk changes in place, the ID3v2 tag in its
    /// chunk.
    #[test]
    fn aiff_c() {
        let a = false;
        let comm = [COMM, b"NONE", b"\x0enot compressed\0"].concat();
        let body = [
            c(b"FVER", &[0xA2, 0x80, 0x51, 0x40], a),
            c(b"COMM", &comm, a),
            c(b"NAME", b"Old", a),
            c(b"ID3 ", &id3("T"), a),
            c(b"SSND", &[0; 12], a),
        ];
        let mut bytes = file(false, &body.concat(), 0);
        bytes[8..12].copy_from_slice(b"AIFC");
        let out = copy(&bytes, Kind::Aiff, &[("TITLE", &["New"]), ("MOOD", &["calm"])]);
        assert_eq!(&out[8..12], b"AIFC");
        assert_eq!(u32::from_be_bytes([out[4], out[5], out[6], out[7]]) as usize, out.len() - 8);
        let (old, new) = (chunks_of(&bytes, a), chunks_of(&out, a));
        let ids: Vec<[u8; 4]> = new.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [*b"FVER", *b"COMM", *b"NAME", *b"ID3 ", *b"SSND"]);
        for i in [0, 1, 4] {
            assert_eq!(new[i], old[i], "chunk {i}");
        }
        assert_eq!(new[2].1, c(b"NAME", b"New", a));
        let lofty = AiffFile::read_from(&mut Cursor::new(&out), options()).unwrap();
        assert_eq!(lofty.text_chunks().and_then(|t| t.name.as_deref()), Some("New"));
        let t = lofty.id3v2().unwrap();
        assert_eq!(t.len(), 1, "the title is in the NAME chunk only, the mood in the tag");
    }

    /// Files the writer does not take are left as they are, with a plain sentence.
    #[test]
    fn files_not_taken() {
        let w = true;
        let fmt = c(b"fmt ", FMT, w);
        let data = c(b"data", &[1; 100], w);
        let sizes = "This file's chunk sizes do not match its length.";
        let audio = "This file does not have exactly one audio chunk.";
        let mut rf64 = file(true, &[fmt.clone(), data.clone()].concat(), 0);
        rf64[..4].copy_from_slice(b"RF64");
        // A stream of unknown length: header and data sizes 0xFFFFFFFF.
        let mut stream = file(true, &[&fmt[..], b"data\xFF\xFF\xFF\xFF", &[7; 1000]].concat(), 0);
        stream[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        // A data chunk whose header fits but not its data.
        let mut cut = file(true, &[fmt.clone(), data.clone()].concat(), 0);
        cut.truncate(cut.len() - 4);
        // A tag chunk past the header's size.
        let after = c(b"id3 ", &id3("T"), w);
        let cases: [(&str, Vec<u8>, &str); 7] = [
            ("RF64", rf64, "Tags are written into RIFF WAV files only, and this one is not."),
            ("stream", stream, sizes),
            ("cut", cut, sizes),
            ("size inside a chunk", file(true, &[fmt.clone(), data.clone()].concat(), -2), sizes),
            ("chunk after the size", file(true, &[&fmt[..], &data, &after].concat(), -(after.len() as i64)), sizes),
            ("no data", file(true, &fmt, 0), audio),
            ("two data", file(true, &[fmt.clone(), data.clone(), data.clone()].concat(), 0), audio),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (what, bytes, why) in cases {
            assert_eq!(check(&mut Cursor::new(&bytes), Kind::Wav).unwrap(), Err(why.to_owned()), "{what}");
            let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
            std::fs::write(&src, &bytes).unwrap();
            let e = write(Kind::Wav, &src, &dst, &set(&[("TITLE", &["New"])])).unwrap_err();
            assert!(matches!(&e, szn_model::Error::Unsupported(m) if m == why), "{what}: {e}");
            assert!(!dst.exists(), "{what}");
        }
        let mut form = file(false, &[c(b"COMM", COMM, false), c(b"SSND", &[0; 12], false)].concat(), 0);
        assert_eq!(check(&mut Cursor::new(&form), Kind::Aiff).unwrap(), Ok(()));
        form[8..12].copy_from_slice(b"8SVX");
        let not_aiff = "Tags are written into AIFF files only, and this one is not.";
        assert_eq!(check(&mut Cursor::new(&form), Kind::Aiff).unwrap(), Err(not_aiff.to_owned()));

        // Over 4 GiB (a sparse file).
        let big = dir.path().join("big");
        std::fs::write(&big, file(true, &[fmt, data].concat(), 0)).unwrap();
        std::fs::OpenOptions::new().write(true).open(&big).unwrap().set_len(u64::from(u32::MAX) + 9).unwrap();
        let mut f = std::fs::File::open(&big).unwrap();
        assert_eq!(check(&mut f, Kind::Wav).unwrap(), Err(TOO_BIG.to_owned()));
    }

    #[test]
    fn aiff_text_chunks_change_in_place() {
        let a = false;
        let body = [
            c(b"COMM", COMM, a),
            c(b"NAME", b"Old", a),
            c(b"ANNO", b"a", a),
            c(b"AUTH", b"Who", a),
            c(b"SSND", &[1; 12], a),
            c(b"ANNO", b"b", a),
        ];
        let bytes = file(false, &body.concat(), 0);
        let out = copy(&bytes, Kind::Aiff, &[("TITLE", &["New"]), ("COMMENT", &["x", "y"])]);
        let want = [
            c(b"COMM", COMM, a),
            c(b"NAME", b"New", a),
            c(b"ANNO", b"x", a),
            c(b"ANNO", b"y", a),
            c(b"AUTH", b"Who", a),
            c(b"SSND", &[1; 12], a),
        ];
        assert_eq!(out, file(false, &want.concat(), 0));
    }
}
