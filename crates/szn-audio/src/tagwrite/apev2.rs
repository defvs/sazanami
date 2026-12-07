//! WavPack, APE, TAK and TTA: the APEv2 tag at the end of the file (before an ID3v1 tag, if any) is rebuilt with
//! the changed names; its other items keep their bytes (keys, flags, values) and their order, and everything before
//! the tag (the audio) is copied as it is. A file without an APEv2 tag gets one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use szn_model::Result;

use crate::source::ReadSeek;
use crate::tags::ape_name;
use crate::{enc, invalid};

const HAS_HEADER: u32 = 1 << 31;
const IS_HEADER: u32 = 1 << 29;

struct Item {
    flags: u32,
    key: Vec<u8>,
    value: Vec<u8>,
}

impl Item {
    /// The Vorbis comment name of a text item; `None` for binary and link items.
    fn name(&self) -> Option<String> {
        ((self.flags >> 1) & 3 == 0).then(|| ape_name(&String::from_utf8_lossy(&self.key).to_uppercase()))
    }
}

/// Where the tag is and what it holds.
struct Found {
    /// Offset of the tag (its header, when it has one).
    start: u64,
    /// The footer's flags.
    flags: u32,
    items: Vec<Item>,
}

/// The end of the audio before an ID3v1 tag, and that tag's bytes.
fn id3v1(r: &mut dyn ReadSeek, len: u64) -> std::io::Result<(u64, Option<Vec<u8>>)> {
    if len >= 128 {
        let mut b = vec![0u8; 128];
        r.seek(SeekFrom::Start(len - 128))?;
        r.read_exact(&mut b)?;
        if &b[..3] == b"TAG" {
            return Ok((len - 128, Some(b)));
        }
    }
    Ok((len, None))
}

fn find(r: &mut dyn ReadSeek, end: u64) -> std::result::Result<Option<Found>, String> {
    if end < 32 {
        return Ok(None);
    }
    let mut f = [0u8; 32];
    r.seek(SeekFrom::Start(end - 32)).map_err(|e| e.to_string())?;
    r.read_exact(&mut f).map_err(|e| e.to_string())?;
    if &f[..8] != b"APETAGEX" {
        return Ok(None);
    }
    let le = |i: usize| u32::from_le_bytes(f[i..i + 4].try_into().unwrap());
    if le(8) != 2000 {
        return Err("This file has an APEv1 tag.".into());
    }
    let (size, count, flags) = (u64::from(le(12)), le(16), le(20));
    let header = if flags & HAS_HEADER != 0 { 32 } else { 0 };
    if size < 32 || size + header > end || size > 16 << 20 {
        return Err("This file's APEv2 tag is damaged.".into());
    }
    let mut data = vec![0u8; (size - 32) as usize];
    r.seek(SeekFrom::Start(end - size)).map_err(|e| e.to_string())?;
    r.read_exact(&mut data).map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    let mut p = 0usize;
    for _ in 0..count {
        let bad = || "This file's APEv2 tag is damaged.".to_string();
        if p + 8 > data.len() {
            return Err(bad());
        }
        let vlen = u32::from_le_bytes(data[p..p + 4].try_into().unwrap()) as usize;
        let iflags = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap());
        p += 8;
        let kend = data[p..].iter().position(|&b| b == 0).ok_or_else(bad)? + p;
        let key = data[p..kend].to_vec();
        p = kend + 1;
        if p + vlen > data.len() {
            return Err(bad());
        }
        items.push(Item { flags: iflags, key, value: data[p..p + vlen].to_vec() });
        p += vlen;
    }
    Ok(Some(Found { start: end - size - header, flags, items }))
}

pub(super) fn check(r: &mut dyn ReadSeek, len: u64) -> std::result::Result<(), String> {
    let mut h = [0u8; 10];
    r.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    if r.read_exact(&mut h).is_ok() && crate::flacmeta::id3v2_len(&h).is_some() {
        return Err("This file has an ID3v2 tag at its start.".into());
    }
    let (end, _) = id3v1(r, len).map_err(|e| e.to_string())?;
    find(r, end).map(|_| ())
}

/// The APEv2 key for a name that is new to the file.
fn new_key(spelled: &str) -> String {
    match spelled.to_uppercase().as_str() {
        "DATE" => "Year",
        "TRACKNUMBER" => "Track",
        "DISCNUMBER" => "Disc",
        "ALBUMARTIST" => "Album Artist",
        "TITLE" => "Title",
        "ARTIST" => "Artist",
        "ALBUM" => "Album",
        "GENRE" => "Genre",
        "COMMENT" => "Comment",
        "COMPOSER" => "Composer",
        _ => spelled,
    }
    .to_owned()
}

pub(super) fn write(src: &Path, dst: &Path, set: &[(String, Vec<Vec<u8>>)]) -> Result<()> {
    let mut raw = File::open(src)?;
    let len = raw.metadata()?.len();
    let (end, tail) = id3v1(&mut raw, len)?;
    let found = find(&mut raw, end).map_err(crate::unsupported)?;
    let (cut, flags, mut items) = match found {
        Some(f) => (f.start, f.flags & !IS_HEADER, f.items),
        None => (end, HAS_HEADER, Vec::new()),
    };
    for (spelled, values) in set {
        let upper = spelled.to_uppercase();
        let at: Vec<usize> = (0..items.len()).filter(|&i| items[i].name().as_deref() == Some(&upper)).collect();
        let (key, iflags) = match at.first() {
            Some(&i) => (items[i].key.clone(), items[i].flags & !(3 << 1)),
            None => (new_key(spelled).into_bytes(), 0),
        };
        if !(2..=255).contains(&key.len()) || key.iter().any(|&b| !(0x20..=0x7e).contains(&b)) {
            return Err(invalid(format!("{spelled:?} cannot be an APEv2 item key")));
        }
        if values.iter().any(|v| v.contains(&0)) {
            return Err(invalid(format!("a value of {spelled} holds a NUL character")));
        }
        let place = at.first().copied().unwrap_or(items.len());
        for &i in at.iter().rev() {
            items.remove(i);
        }
        if !values.is_empty() {
            items.insert(place.min(items.len()), Item { flags: iflags, key, value: values.join(&0u8) });
        }
    }
    let mut body = Vec::new();
    for it in &items {
        body.extend_from_slice(&(it.value.len() as u32).to_le_bytes());
        body.extend_from_slice(&it.flags.to_le_bytes());
        body.extend_from_slice(&it.key);
        body.push(0);
        body.extend_from_slice(&it.value);
    }
    if body.len() > 16 << 20 {
        return Err(enc("APEv2 tag over 16 MiB"));
    }
    let edge = |extra: u32| {
        let mut b = Vec::with_capacity(32);
        b.extend_from_slice(b"APETAGEX");
        b.extend_from_slice(&2000u32.to_le_bytes());
        b.extend_from_slice(&(body.len() as u32 + 32).to_le_bytes());
        b.extend_from_slice(&(items.len() as u32).to_le_bytes());
        b.extend_from_slice(&(flags | extra).to_le_bytes());
        b.extend_from_slice(&[0; 8]);
        b
    };
    let mut out = super::create(dst)?;
    raw.seek(SeekFrom::Start(0))?;
    std::io::copy(&mut (&mut raw).take(cut), &mut out)?;
    if !items.is_empty() {
        if flags & HAS_HEADER != 0 {
            out.write_all(&edge(IS_HEADER))?;
        }
        out.write_all(&body)?;
        out.write_all(&edge(0))?;
    }
    if let Some(t) = tail {
        out.write_all(&t)?;
    }
    out.flush()?;
    super::finish(out)
}
