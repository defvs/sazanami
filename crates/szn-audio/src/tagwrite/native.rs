//! WAV, AIFF and MP4, through lofty, on a copy of the file: the items of the changed names are taken out of every
//! tag of the file, and their new values go into one of them (where the name was, else the file's ID3v2 tag, else
//! the RIFF INFO list or AIFF text chunks when the name has a place there, else a new ID3v2 tag). Items of other
//! names keep their values; lofty writes each tag anew (ID3v2 as version 2.4).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use lofty::TextEncoding;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::AudioFile;
use lofty::id3::v2::{
    CommentFrame, ExtendedTextFrame, Frame, FrameId, Id3v2Tag, TextInformationFrame, TimestampFrame,
    UnsynchronizedTextFrame,
};
use lofty::iff::aiff::{AiffFile, AiffTextChunks};
use lofty::iff::wav::{RiffInfoList, WavFile};
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst, Mp4File};
use lofty::tag::items::Timestamp;
use szn_model::Result;

use super::text;
use crate::decode::Kind;
use crate::tags::{id3_name, mp4_name, riff_info_name};
use crate::{enc, invalid, unsupported};

type Set = [(String, Vec<Vec<u8>>)];

/// `r` reads the file from its start.
pub(super) fn check_wav(r: &mut dyn Read) -> std::result::Result<(), String> {
    let mut h = [0u8; 4];
    r.read_exact(&mut h).map_err(|e| e.to_string())?;
    if &h != b"RIFF" {
        return Err("Tags are written into RIFF WAV files only, and this one is not.".into());
    }
    Ok(())
}

fn options() -> ParseOptions {
    ParseOptions::new().read_properties(false).parsing_mode(ParsingMode::BestAttempt)
}

fn lofty_err(e: impl std::fmt::Display) -> szn_model::Error {
    enc(format!("tags: {e}"))
}

/// Writes the tags in place; [`szn_model::Error::Unsupported`] (a plain sentence) for an edit the file cannot hold.
pub(super) fn write(kind: Kind, path: &Path, set: &Set) -> Result<()> {
    let mut file = szn_sys::vfs::open_rw(path)?;
    match kind {
        Kind::Wav => {
            let mut wav = WavFile::read_from(&mut file, options()).map_err(lofty_err)?;
            if let Some(t) = wav.id3v2_mut() {
                id3_plain(t);
            }
            for (spelled, values) in set {
                wav_set(&mut wav, spelled, values)?;
            }
            file.seek(SeekFrom::Start(0))?;
            wav.save_to(&mut file, WriteOptions::default()).map_err(lofty_err)?;
        }
        Kind::Aiff => {
            let mut aiff = AiffFile::read_from(&mut file, options()).map_err(lofty_err)?;
            if let Some(t) = aiff.id3v2_mut() {
                id3_plain(t);
            }
            for (spelled, values) in set {
                aiff_set(&mut aiff, spelled, values)?;
            }
            file.seek(SeekFrom::Start(0))?;
            aiff.save_to(&mut file, WriteOptions::default()).map_err(lofty_err)?;
        }
        Kind::Mp4 => {
            let mut mp4 = Mp4File::read_from(&mut file, options()).map_err(lofty_err)?;
            if mp4.ilst().is_none() {
                mp4.set_ilst(Ilst::new());
            }
            mp4_set(mp4.ilst_mut().expect("set above"), set)?;
            file.seek(SeekFrom::Start(0))?;
            mp4.save_to(&mut file, WriteOptions::default()).map_err(lofty_err)?;
        }
        _ => return Err(invalid(format!("{} tags are not written through lofty", kind.name()))),
    }
    file.sync_all()?;
    Ok(())
}

/// The RIFF INFO key for a name that is new to the list.
fn info_key(upper: &str) -> Option<&'static str> {
    Some(match upper {
        "TITLE" => "INAM",
        "ARTIST" => "IART",
        "ALBUM" => "IPRD",
        "DATE" => "ICRD",
        "GENRE" => "IGNR",
        "COMMENT" => "ICMT",
        "TRACKNUMBER" => "ITRK",
        _ => return None,
    })
}

fn wav_set(wav: &mut WavFile, spelled: &str, values: &[Vec<u8>]) -> Result<()> {
    let upper = spelled.to_uppercase();
    let info_had: Option<String> =
        wav.riff_info().and_then(|i| i.into_iter().find(|(k, _)| riff_info_name(k) == upper).map(|(k, _)| k.clone()));
    if let Some(info) = wav.riff_info_mut() {
        info_remove(info, &upper);
    }
    let removed = match wav.id3v2_mut() {
        Some(t) => id3_remove(t, &upper),
        None => Vec::new(),
    };
    if values.is_empty() {
        return Ok(());
    }
    let key = info_had.clone().or_else(|| info_key(&upper).map(str::to_owned));
    let to_info = values.len() == 1
        && key.is_some()
        && (info_had.is_some() || (removed.is_empty() && wav.id3v2().is_none() && wav.riff_info().is_some()));
    if to_info {
        let info = match wav.riff_info_mut() {
            Some(i) => i,
            None => {
                wav.set_riff_info(RiffInfoList::new());
                wav.riff_info_mut().expect("set above")
            }
        };
        info.insert(key.expect("checked above"), text(&values[0]));
        return Ok(());
    }
    if wav.id3v2().is_none() {
        wav.set_id3v2(Id3v2Tag::new());
    }
    id3_insert(wav.id3v2_mut().expect("set above"), spelled, values, &removed)
}

fn info_remove(info: &mut RiffInfoList, upper: &str) {
    let keys: Vec<String> =
        (&*info).into_iter().filter(|(k, _)| riff_info_name(k) == upper).map(|(k, _)| k.clone()).collect();
    for k in keys {
        while info.remove(&k).is_some() {}
    }
}

/// lofty keeps the flags that say how a frame was stored (compressed, unsynchronised, with a data length indicator)
/// and the tag's unsynchronisation flag, but writes every frame plain: with the flags left, the frames would not read
/// back as they were. An encrypted frame keeps its flags (lofty does not read it; it would be found lost). lofty also
/// writes a WXXX frame's URL in the encoding of its description, where it must be Latin-1: a UTF-16 one is written
/// in UTF-8, the same bytes as Latin-1 for an ASCII URL (any other is found lost).
fn id3_plain(tag: &mut Id3v2Tag) {
    let mut flags = *tag.flags();
    flags.unsynchronisation = false;
    tag.set_flags(flags);
    tag.retain_mut(|f| {
        let mut flags = f.flags();
        if flags.encryption.is_none() {
            flags.compression = false;
            flags.data_length_indicator = None;
            flags.unsynchronisation = false;
            f.set_flags(flags);
        }
        if let Frame::UserUrl(u) = f
            && matches!(u.encoding, TextEncoding::UTF16 | TextEncoding::UTF16BE)
        {
            u.encoding = TextEncoding::UTF8;
        }
        true
    });
}

/// Takes the frames of a name out of an ID3v2 tag and gives them back, in order.
fn id3_remove(tag: &mut Id3v2Tag, upper: &str) -> Vec<Frame<'static>> {
    let out: Vec<Frame<'static>> = tag.iter().filter(|f| id3_name(f).as_deref() == Some(upper)).cloned().collect();
    tag.retain(|f| id3_name(f).as_deref() != Some(upper));
    out
}

/// The ID3v2 text frame for a name that is new to the tag.
fn id3_text_id(upper: &str) -> Option<&'static str> {
    Some(match upper {
        "TITLE" => "TIT2",
        "ARTIST" => "TPE1",
        "ALBUM" => "TALB",
        "ALBUMARTIST" => "TPE2",
        "TRACKNUMBER" => "TRCK",
        "DISCNUMBER" => "TPOS",
        "GENRE" => "TCON",
        "COMPOSER" => "TCOM",
        _ => return None,
    })
}

fn frame_id(id: &str) -> Result<FrameId<'static>> {
    FrameId::new(id.to_owned()).map_err(|e| invalid(format!("ID3v2 frame {id}: {e}")))
}

/// A date frame: a timestamp when the value reads back the same as one, else text.
fn date_frame(id: FrameId<'static>, joined: String) -> Frame<'static> {
    match joined.parse::<Timestamp>() {
        Ok(ts) if ts.to_string() == joined => Frame::Timestamp(TimestampFrame::new(id, TextEncoding::UTF8, ts)),
        _ => Frame::Text(TextInformationFrame::new(id, TextEncoding::UTF8, joined)),
    }
}

/// Puts the values of a name into an ID3v2 tag as one frame, of the kind the name's old frame was.
fn id3_insert(tag: &mut Id3v2Tag, spelled: &str, values: &[Vec<u8>], removed: &[Frame<'static>]) -> Result<()> {
    let upper = spelled.to_uppercase();
    let joined = values.iter().map(|v| text(v)).collect::<Vec<_>>().join("\0");
    let utf8 = TextEncoding::UTF8;
    let frame = match removed.first() {
        Some(Frame::Text(f)) => Frame::Text(TextInformationFrame::new(frame_id(f.id().as_str())?, utf8, joined)),
        Some(Frame::UserText(f)) => {
            Frame::UserText(ExtendedTextFrame::new(utf8, f.description.clone().into_owned(), joined))
        }
        // Not the old frame's description: COMM frames of other uses (iTunes' "iTunNORM", say) are taken out too,
        // and players hide a comment with a description.
        Some(Frame::Comment(f)) => Frame::Comment(CommentFrame::new(utf8, f.language, String::new(), joined)),
        Some(Frame::UnsynchronizedText(f)) => Frame::UnsynchronizedText(UnsynchronizedTextFrame::new(
            utf8,
            f.language,
            f.description.clone().into_owned(),
            joined,
        )),
        Some(Frame::Timestamp(f)) => date_frame(frame_id(f.id().as_str())?, joined),
        Some(_) => return Err(unsupported(format!("{upper} is held in an ID3v2 link frame, which is not written."))),
        None => match upper.as_str() {
            "DATE" => date_frame(frame_id("TDRC")?, joined),
            "COMMENT" => Frame::Comment(CommentFrame::new(utf8, *b"XXX", String::new(), joined)),
            u => match id3_text_id(u) {
                Some(id) => Frame::Text(TextInformationFrame::new(frame_id(id)?, utf8, joined)),
                None => Frame::UserText(ExtendedTextFrame::new(utf8, spelled.to_owned(), joined)),
            },
        },
    };
    tag.insert(frame);
    Ok(())
}

fn aiff_set(aiff: &mut AiffFile, spelled: &str, values: &[Vec<u8>]) -> Result<()> {
    let upper = spelled.to_uppercase();
    let field = matches!(upper.as_str(), "TITLE" | "ARTIST" | "COPYRIGHT" | "COMMENT");
    let in_text = aiff.text_chunks().is_some_and(|c| match upper.as_str() {
        "TITLE" => c.name.is_some(),
        "ARTIST" => c.author.is_some(),
        "COPYRIGHT" => c.copyright().is_some(),
        "COMMENT" => c.annotations.as_ref().is_some_and(|a| !a.is_empty()),
        _ => false,
    });
    if let Some(c) = aiff.text_chunks_mut() {
        match upper.as_str() {
            "TITLE" => c.name = None,
            "ARTIST" => c.author = None,
            "COPYRIGHT" => c.remove_copyright(),
            "COMMENT" => c.annotations = None,
            _ => {}
        }
    }
    let removed = match aiff.id3v2_mut() {
        Some(t) => id3_remove(t, &upper),
        None => Vec::new(),
    };
    if values.is_empty() {
        return Ok(());
    }
    let to_text = field
        && (values.len() == 1 || upper == "COMMENT")
        && (in_text || (removed.is_empty() && aiff.id3v2().is_none() && aiff.text_chunks().is_some()));
    if to_text {
        if aiff.text_chunks().is_none() {
            aiff.set_text_chunks(AiffTextChunks::new());
        }
        let c = aiff.text_chunks_mut().expect("set above");
        let one = text(&values[0]);
        match upper.as_str() {
            "TITLE" => c.name = Some(one),
            "ARTIST" => c.author = Some(one),
            "COPYRIGHT" => c.set_copyright(one),
            _ => c.annotations = Some(values.iter().map(|v| text(v)).collect()),
        }
        return Ok(());
    }
    if aiff.id3v2().is_none() {
        aiff.set_id3v2(Id3v2Tag::new());
    }
    id3_insert(aiff.id3v2_mut().expect("set above"), spelled, values, &removed)
}

/// The `ilst` atom for a name that is new to it.
fn mp4_ident(spelled: &str) -> AtomIdent<'static> {
    let fourcc = |f: &[u8; 4]| AtomIdent::Fourcc(*f);
    match spelled.to_uppercase().as_str() {
        "TITLE" => fourcc(b"\xa9nam"),
        "ARTIST" => fourcc(b"\xa9ART"),
        "ALBUM" => fourcc(b"\xa9alb"),
        "ALBUMARTIST" => fourcc(b"aART"),
        "DATE" => fourcc(b"\xa9day"),
        "GENRE" => fourcc(b"\xa9gen"),
        "COMPOSER" => fourcc(b"\xa9wrt"),
        "COMMENT" => fourcc(b"\xa9cmt"),
        _ => AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: spelled.to_owned().into() },
    }
}

fn is_pictures(atom: &Atom<'_>) -> bool {
    atom.data().any(|d| matches!(d, AtomData::Picture(_)))
}

fn mp4_set(ilst: &mut Ilst, set: &Set) -> Result<()> {
    let wanted = |name: &str| -> Vec<Vec<u8>> {
        set.iter().find(|(s, _)| s.to_uppercase() == name).map(|(_, v)| v.clone()).unwrap_or_default()
    };
    let has = |name: &str| set.iter().any(|(s, _)| s.to_uppercase() == name);
    for (n, total, fourcc, len) in
        [("TRACKNUMBER", "TRACKTOTAL", *b"trkn", 8usize), ("DISCNUMBER", "DISCTOTAL", *b"disk", 6usize)]
    {
        if !has(n) && !has(total) {
            continue;
        }
        let ident = AtomIdent::Fourcc(fourcc);
        let old: Option<(u16, u16)> = ilst.get(&ident).and_then(|a| {
            a.data().find_map(|d| match d {
                AtomData::Unknown { data, .. } if data.len() >= 6 => {
                    Some((u16::from_be_bytes([data[2], data[3]]), u16::from_be_bytes([data[4], data[5]])))
                }
                _ => None,
            })
        });
        let number = |name: &str, old: u16| -> Result<u16> {
            if !has(name) {
                return Ok(old);
            }
            match wanted(name).as_slice() {
                [] => Ok(0),
                [v] => {
                    text(v).trim().parse().map_err(|_| unsupported(format!("{name} must be a number in an MP4 file.")))
                }
                _ => Err(unsupported(format!("{name} takes one value in an MP4 file."))),
            }
        };
        let (a, b) = old.unwrap_or((0, 0));
        let (a, b) = (number(n, a)?, number(total, b)?);
        ilst.retain(|atom| *atom.ident() != ident);
        if a != 0 || b != 0 {
            let mut data = vec![0u8; len];
            data[2..4].copy_from_slice(&a.to_be_bytes());
            data[4..6].copy_from_slice(&b.to_be_bytes());
            ilst.insert(Atom::new(ident, AtomData::Unknown { code: DataType::Reserved, data }));
        }
    }
    for (spelled, values) in set {
        let upper = spelled.to_uppercase();
        if ["TRACKNUMBER", "TRACKTOTAL", "DISCNUMBER", "DISCTOTAL"].contains(&upper.as_str()) {
            continue;
        }
        let matches = |a: &Atom<'_>| !is_pictures(a) && mp4_name(a.ident()).as_deref() == Some(upper.as_str());
        let first: Option<Atom<'static>> = (&*ilst).into_iter().find(|a| matches(a)).cloned();
        ilst.retain(|a| !matches(a));
        if values.is_empty() {
            continue;
        }
        let ident = match &first {
            Some(a) => a.ident().clone().into_owned(),
            None => mp4_ident(spelled),
        };
        let typed = |v: &str| -> Option<AtomData> {
            match first.as_ref()?.data().next()? {
                AtomData::SignedInteger(_) => v.parse().ok().map(AtomData::SignedInteger),
                AtomData::UnsignedInteger(_) => v.parse().ok().map(AtomData::UnsignedInteger),
                AtomData::Bool(_) => match v {
                    "1" => Some(AtomData::Bool(true)),
                    "0" => Some(AtomData::Bool(false)),
                    _ => None,
                },
                _ => None,
            }
        };
        let data: Vec<AtomData> = values
            .iter()
            .map(|v| {
                let s = text(v);
                typed(&s).unwrap_or(AtomData::UTF8(s))
            })
            .collect();
        if let Some(atom) = Atom::from_collection(ident, data) {
            ilst.insert(atom);
        }
    }
    Ok(())
}
