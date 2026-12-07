//! Tags snapshots (SPEC §5): FLAC metadata copied as raw bytes, other formats mapped to Vorbis comment names
//! (SPEC §12), and re-embedding a snapshot into a FLAC header (SPEC §10).

use std::io::SeekFrom;

use lofty::config::{ParseOptions, ParsingMode};
use lofty::file::AudioFile;
use lofty::id3::v2::{Frame, Id3v2Tag};
use szn_model::release::{Picture, TagsFile};
use szn_model::{BlobHash, Result};

use crate::flacmeta::{self, Block, FlacMeta, PictureBlock, VorbisComment};
use crate::source::ReadSeek;
use crate::{enc, invalid};

/// The tags of one file and the data of its pictures, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tags {
    /// What the snapshot stores (`path`, `disc` and `n` empty).
    pub file: TagsFile,
    /// The data of each picture of `file.pictures`.
    pub pictures: Vec<Vec<u8>>,
}

impl Tags {
    fn empty() -> Self {
        Tags {
            file: TagsFile {
                path: None,
                disc: None,
                n: None,
                vendor: Vec::new(),
                comments: Vec::new(),
                pictures: Vec::new(),
                cuesheet: None,
            },
            pictures: Vec::new(),
        }
    }

    fn comment(&mut self, key: &str, value: &str) {
        let mut c = key.as_bytes().to_vec();
        c.push(b'=');
        c.extend_from_slice(value.as_bytes());
        self.file.comments.push(c);
    }

    /// One comment per value of a text field (ID3v2.4 and APEv2 separate values with NUL).
    fn values(&mut self, key: &str, value: &str) {
        for v in value.split('\0') {
            self.comment(key, v);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn picture(&mut self, picture_type: u32, mime: String, desc: Vec<u8>, dims: [u32; 4], data: Vec<u8>) {
        self.file.pictures.push(Picture {
            picture_type,
            mime,
            desc,
            width: dims[0],
            height: dims[1],
            depth: dims[2],
            colors: dims[3],
            blob: BlobHash(*blake3::hash(&data).as_bytes()),
        });
        self.pictures.push(data);
    }
}

/// The MIME type of an image from its first bytes ("" when unknown).
pub fn sniff_mime(data: &[u8]) -> &'static str {
    if data.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"GIF8") {
        "image/gif"
    } else if data.starts_with(b"BM") {
        "image/bmp"
    } else {
        ""
    }
}

/// The tags of a FLAC file from its metadata (read with [`flacmeta::Keep::Tags`] or `All`): the vendor string and
/// comments of its VORBIS_COMMENT block, its PICTURE blocks and its CUESHEET block, all copied verbatim.
pub fn from_flac(meta: &FlacMeta) -> Result<Tags> {
    let mut t = Tags::empty();
    let mut seen_vc = false;
    for b in &meta.blocks {
        match b.kind {
            flacmeta::VORBIS_COMMENT => {
                let vc = VorbisComment::parse(&b.data)?;
                if !seen_vc {
                    t.file.vendor = vc.vendor;
                    seen_vc = true;
                }
                t.file.comments.extend(vc.comments);
            }
            flacmeta::PICTURE => {
                let p = PictureBlock::parse(&b.data)?;
                let mime = String::from_utf8_lossy(&p.mime).into_owned();
                t.picture(p.picture_type, mime, p.desc, [p.width, p.height, p.depth, p.colors], p.data);
            }
            flacmeta::CUESHEET if t.file.cuesheet.is_none() => t.file.cuesheet = Some(b.data.clone()),
            _ => {}
        }
    }
    Ok(t)
}

/// The FLAC metadata blocks that carry a snapshot: VORBIS_COMMENT (always, even when empty), PICTURE blocks in
/// order, and CUESHEET.
pub fn to_flac_blocks(file: &TagsFile, pictures: &[Vec<u8>]) -> Result<Vec<Block>> {
    if pictures.len() != file.pictures.len() {
        return Err(invalid("picture data does not match the snapshot"));
    }
    let mut blocks = Vec::new();
    let vc = VorbisComment { vendor: file.vendor.clone(), comments: file.comments.clone() };
    blocks.push(Block { kind: flacmeta::VORBIS_COMMENT, data: vc.to_bytes() });
    if let Some(cue) = &file.cuesheet {
        blocks.push(Block { kind: flacmeta::CUESHEET, data: cue.clone() });
    }
    for (p, data) in file.pictures.iter().zip(pictures) {
        if BlobHash(*blake3::hash(data).as_bytes()) != p.blob {
            return Err(invalid("picture data does not match its hash"));
        }
        let pb = PictureBlock {
            picture_type: p.picture_type,
            mime: p.mime.as_bytes().to_vec(),
            desc: p.desc.clone(),
            width: p.width,
            height: p.height,
            depth: p.depth,
            colors: p.colors,
            data: data.clone(),
        };
        blocks.push(Block { kind: flacmeta::PICTURE, data: pb.to_bytes() });
    }
    Ok(blocks)
}

fn options() -> ParseOptions {
    ParseOptions::new().read_properties(false).parsing_mode(ParsingMode::BestAttempt)
}

fn lofty_err(e: lofty::error::FileParseError) -> szn_model::Error {
    let mut msg = format!("tags: {e}");
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg.push_str(&format!(": {s}"));
        source = s.source();
    }
    enc(msg)
}

/// The Vorbis comment name of the ID3v2 frames of an ID (SPEC §12) that carry text, but for `TXXX`.
pub(crate) fn id3_mapped(id: &str) -> String {
    match id {
        "TIT2" => "TITLE",
        "TPE1" => "ARTIST",
        "TALB" => "ALBUM",
        "TPE2" => "ALBUMARTIST",
        "TRCK" => "TRACKNUMBER",
        "TPOS" => "DISCNUMBER",
        "TDRC" | "TYER" => "DATE",
        "TCON" => "GENRE",
        "TCOM" => "COMPOSER",
        "COMM" => "COMMENT",
        other => other,
    }
    .to_ascii_uppercase()
}

/// The Vorbis comment name of an ID3v2 frame (SPEC §12), or `None` for a frame that carries no text.
pub(crate) fn id3_name(frame: &Frame<'_>) -> Option<String> {
    let mapped = id3_mapped(frame.id().as_str());
    match frame {
        Frame::Text(_) | Frame::Comment(_) | Frame::UnsynchronizedText(_) | Frame::Timestamp(_) | Frame::Url(_) => {
            Some(mapped)
        }
        Frame::UserText(f) => Some(f.description.to_uppercase()),
        _ => None,
    }
}

/// ID3v2 frames mapped as SPEC §12 says.
fn add_id3(t: &mut Tags, tag: &Id3v2Tag) {
    for frame in tag {
        if let Frame::Picture(f) = frame {
            let p = &f.picture;
            let data = p.data().to_vec();
            let mime = p.mime_type().map(|m| m.as_str().to_string()).unwrap_or_else(|| sniff_mime(&data).into());
            let desc = p.description().unwrap_or("").as_bytes().to_vec();
            t.picture(u32::from(p.pic_type().as_u8()), mime, desc, [0; 4], data);
            continue;
        }
        let Some(name) = id3_name(frame) else { continue };
        match frame {
            Frame::Text(f) => t.values(&name, &f.value),
            Frame::UserText(f) => t.values(&name, &f.content),
            Frame::Comment(f) => t.values(&name, &f.content),
            Frame::UnsynchronizedText(f) => t.values(&name, &f.content),
            Frame::Timestamp(f) => t.comment(&name, &f.timestamp.to_string()),
            Frame::Url(f) => t.comment(&name, f.url()),
            _ => {}
        }
    }
}

/// The Vorbis comment name of a RIFF INFO item (SPEC §12).
pub(crate) fn riff_info_name(key: &str) -> String {
    match key {
        "INAM" => "TITLE",
        "IART" => "ARTIST",
        "IPRD" => "ALBUM",
        "ICRD" => "DATE",
        "IGNR" => "GENRE",
        "ICMT" => "COMMENT",
        "ITRK" => "TRACKNUMBER",
        other => other,
    }
    .to_ascii_uppercase()
}

/// The tags of a WAV file: RIFF INFO, then ID3v2.
pub fn from_wav(r: &mut dyn ReadSeek) -> Result<Tags> {
    r.seek(SeekFrom::Start(0))?;
    let wav = lofty::iff::wav::WavFile::read_from(&mut ReadSeekRef(r), options()).map_err(lofty_err)?;
    let mut t = Tags::empty();
    if let Some(info) = wav.riff_info() {
        for (k, v) in info {
            t.values(&riff_info_name(k), v);
        }
    }
    if let Some(id3) = wav.id3v2() {
        add_id3(&mut t, id3);
    }
    Ok(t)
}

/// The tags of an AIFF file: text chunks (NAME, AUTH, ANNO, `(c) `, as TITLE, ARTIST, COMMENT, COPYRIGHT), then
/// ID3v2.
pub fn from_aiff(r: &mut dyn ReadSeek) -> Result<Tags> {
    r.seek(SeekFrom::Start(0))?;
    let aiff = lofty::iff::aiff::AiffFile::read_from(&mut ReadSeekRef(r), options()).map_err(lofty_err)?;
    let mut t = Tags::empty();
    if let Some(c) = aiff.text_chunks() {
        if let Some(v) = &c.name {
            t.values("TITLE", v);
        }
        if let Some(v) = &c.author {
            t.values("ARTIST", v);
        }
        if let Some(v) = c.copyright() {
            t.values("COPYRIGHT", v);
        }
        if let Some(a) = &c.annotations {
            for v in a {
                t.values("COMMENT", v);
            }
        }
    }
    if let Some(id3) = aiff.id3v2() {
        add_id3(&mut t, id3);
    }
    Ok(t)
}

/// The tags of an MP4 file (its `ilst` atom).
pub fn from_mp4(r: &mut dyn ReadSeek) -> Result<Tags> {
    use lofty::mp4::{AtomData, AtomIdent};
    r.seek(SeekFrom::Start(0))?;
    let mp4 = lofty::mp4::Mp4File::read_from(&mut ReadSeekRef(r), options()).map_err(lofty_err)?;
    let mut t = Tags::empty();
    let Some(ilst) = mp4.ilst() else { return Ok(t) };
    for atom in ilst {
        let Some(key) = mp4_name(atom.ident()) else {
            let AtomIdent::Fourcc(f) = atom.ident() else { continue };
            let (n, total) = if f == b"trkn" { ("TRACKNUMBER", "TRACKTOTAL") } else { ("DISCNUMBER", "DISCTOTAL") };
            for d in atom.data() {
                if let AtomData::Unknown { data, .. } = d
                    && data.len() >= 6
                {
                    let a = u16::from_be_bytes([data[2], data[3]]);
                    let b = u16::from_be_bytes([data[4], data[5]]);
                    if a != 0 {
                        t.comment(n, &a.to_string());
                    }
                    if b != 0 {
                        t.comment(total, &b.to_string());
                    }
                }
            }
            continue;
        };
        for d in atom.data() {
            match d {
                AtomData::UTF8(s) | AtomData::UTF16(s) => t.values(&key, s),
                AtomData::SignedInteger(i) => t.comment(&key, &i.to_string()),
                AtomData::UnsignedInteger(i) => t.comment(&key, &i.to_string()),
                AtomData::Bool(b) => t.comment(&key, if *b { "1" } else { "0" }),
                AtomData::Picture(p) => {
                    let data = p.data().to_vec();
                    let mime =
                        p.mime_type().map(|m| m.as_str().to_string()).unwrap_or_else(|| sniff_mime(&data).into());
                    t.picture(3, mime, Vec::new(), [0; 4], data);
                }
                AtomData::Unknown { .. } => {}
            }
        }
    }
    Ok(t)
}

/// The Vorbis comment name of an MP4 `ilst` atom (SPEC §12); `None` for `trkn` and `disk`, which hold two numbers
/// each (TRACKNUMBER and TRACKTOTAL, DISCNUMBER and DISCTOTAL).
pub(crate) fn mp4_name(ident: &lofty::mp4::AtomIdent<'_>) -> Option<String> {
    use lofty::mp4::AtomIdent;
    Some(match ident {
        AtomIdent::Fourcc(f) => match f {
            b"\xa9nam" => "TITLE".into(),
            b"\xa9ART" => "ARTIST".into(),
            b"\xa9alb" => "ALBUM".into(),
            b"aART" => "ALBUMARTIST".into(),
            b"\xa9day" => "DATE".into(),
            b"\xa9gen" => "GENRE".into(),
            b"\xa9wrt" => "COMPOSER".into(),
            b"\xa9cmt" => "COMMENT".into(),
            b"trkn" | b"disk" => return None,
            other => String::from_utf8_lossy(other).to_uppercase(),
        },
        AtomIdent::Freeform { name, .. } => name.to_uppercase(),
    })
}

/// Reads an ID3v2 tag held in memory, by handing it to lofty inside a minimal WAV file.
fn parse_id3_bytes(tag: &[u8]) -> Result<Option<Id3v2Tag>> {
    let mut wav = Vec::with_capacity(tag.len() + 64);
    let body = 4 + 8 + 16 + 8 + 8 + tag.len() + (tag.len() & 1);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(body as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&[1, 0, 2, 0, 0x44, 0xac, 0, 0, 0x10, 0xb1, 2, 0, 4, 0, 16, 0]);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&0u32.to_le_bytes());
    wav.extend_from_slice(b"id3 ");
    wav.extend_from_slice(&(tag.len() as u32).to_le_bytes());
    wav.extend_from_slice(tag);
    if tag.len() & 1 == 1 {
        wav.push(0);
    }
    let f = lofty::iff::wav::WavFile::read_from(&mut std::io::Cursor::new(wav), options()).map_err(lofty_err)?;
    Ok(f.id3v2().cloned())
}

/// The APEv2 picture type of a cover item key.
fn ape_picture_type(key: &str) -> Option<u32> {
    const KEYS: [&str; 21] = [
        "OTHER",
        "PNG ICON",
        "ICON",
        "FRONT",
        "BACK",
        "LEAFLET",
        "MEDIA",
        "LEAD ARTIST",
        "ARTIST",
        "CONDUCTOR",
        "BAND",
        "COMPOSER",
        "LYRICIST",
        "RECORDING LOCATION",
        "DURING RECORDING",
        "DURING PERFORMANCE",
        "VIDEO CAPTURE",
        "FISH",
        "ILLUSTRATION",
        "BAND LOGOTYPE",
        "PUBLISHER LOGOTYPE",
    ];
    let inner = key.strip_prefix("COVER ART (")?.strip_suffix(')')?;
    Some(KEYS.iter().position(|k| *k == inner).unwrap_or(0) as u32)
}

/// The Vorbis comment name of an APEv2 item key, given in upper case (SPEC §12).
pub(crate) fn ape_name(key: &str) -> String {
    match key {
        "YEAR" => "DATE",
        "TRACK" => "TRACKNUMBER",
        "DISC" => "DISCNUMBER",
        "ALBUM ARTIST" => "ALBUMARTIST",
        other => other,
    }
    .to_owned()
}

/// Reads the APEv2 tag at the end of a file (before an ID3v1 tag, if any) and maps it (SPEC §12).
fn add_apev2(t: &mut Tags, r: &mut dyn ReadSeek, len: u64) -> Result<()> {
    let mut end = len;
    if len >= 128 {
        let mut b = [0u8; 3];
        r.seek(SeekFrom::Start(len - 128))?;
        r.read_exact(&mut b)?;
        if &b == b"TAG" {
            end = len - 128;
        }
    }
    if end < 32 {
        return Ok(());
    }
    let mut f = [0u8; 32];
    r.seek(SeekFrom::Start(end - 32))?;
    r.read_exact(&mut f)?;
    if &f[..8] != b"APETAGEX" {
        return Ok(());
    }
    let size = u64::from(u32::from_le_bytes(f[12..16].try_into().unwrap()));
    let count = u32::from_le_bytes(f[16..20].try_into().unwrap());
    if size < 32 || size > end || size > 16 << 20 {
        return Err(enc("bad APEv2 tag size"));
    }
    let mut items = vec![0u8; (size - 32) as usize];
    r.seek(SeekFrom::Start(end - size))?;
    r.read_exact(&mut items)?;
    let mut p = 0usize;
    for _ in 0..count {
        if p + 8 > items.len() {
            return Err(enc("APEv2 tag cut short"));
        }
        let vlen = u32::from_le_bytes(items[p..p + 4].try_into().unwrap()) as usize;
        let flags = u32::from_le_bytes(items[p + 4..p + 8].try_into().unwrap());
        p += 8;
        let kend = items[p..].iter().position(|&b| b == 0).ok_or_else(|| enc("APEv2 key without end"))? + p;
        let key = String::from_utf8_lossy(&items[p..kend]).to_uppercase();
        p = kend + 1;
        if p + vlen > items.len() {
            return Err(enc("APEv2 value cut short"));
        }
        let value = &items[p..p + vlen];
        p += vlen;
        match (flags >> 1) & 3 {
            0 => t.values(&ape_name(&key), &String::from_utf8_lossy(value)),
            1 => {
                if let Some(pt) = ape_picture_type(&key) {
                    let split = value.iter().position(|&b| b == 0).unwrap_or(0);
                    let (desc, data) = if value.get(split) == Some(&0) {
                        (&value[..split], &value[split + 1..])
                    } else {
                        (&[][..], value)
                    };
                    t.picture(pt, sniff_mime(data).into(), desc.to_vec(), [0; 4], data.to_vec());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The tags of a WavPack, APE, TAK or TTA file: an ID3v2 tag at the start, then the APEv2 tag at the end.
pub fn from_apev2_file(r: &mut dyn ReadSeek, len: u64) -> Result<Tags> {
    let mut t = Tags::empty();
    let mut h = [0u8; 10];
    r.seek(SeekFrom::Start(0))?;
    if r.read_exact(&mut h).is_ok()
        && let Some(n) = flacmeta::id3v2_len(&h)
        && n <= len
        && n <= 64 << 20
    {
        let mut tag = vec![0u8; n as usize];
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut tag)?;
        if let Some(id3) = parse_id3_bytes(&tag)? {
            add_id3(&mut t, &id3);
        }
    }
    add_apev2(&mut t, r, len)?;
    Ok(t)
}

/// `&mut dyn ReadSeek` as a sized reader for lofty.
struct ReadSeekRef<'a>(&'a mut dyn ReadSeek);

impl std::io::Read for ReadSeekRef<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Seek for ReadSeekRef<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apev2() {
        let mut items = Vec::new();
        let mut item = |key: &str, flags: u32, value: &[u8]| {
            items.extend_from_slice(&(value.len() as u32).to_le_bytes());
            items.extend_from_slice(&flags.to_le_bytes());
            items.extend_from_slice(key.as_bytes());
            items.push(0);
            items.extend_from_slice(value);
        };
        item("Year", 0, b"2023");
        item("Artist", 0, b"A\0B");
        item("Cover Art (Front)", 2, b"c.jpg\0\xff\xd8\xff\xe0");
        let mut file = b"audio".to_vec();
        file.extend_from_slice(&items);
        file.extend_from_slice(b"APETAGEX");
        file.extend_from_slice(&2000u32.to_le_bytes());
        file.extend_from_slice(&(items.len() as u32 + 32).to_le_bytes());
        file.extend_from_slice(&3u32.to_le_bytes());
        file.extend_from_slice(&[0; 12]);
        let len = file.len() as u64;
        let t = from_apev2_file(&mut std::io::Cursor::new(file), len).unwrap();
        assert_eq!(t.file.comments, [b"DATE=2023".to_vec(), b"ARTIST=A".to_vec(), b"ARTIST=B".to_vec()]);
        assert_eq!(t.file.pictures.len(), 1);
        assert_eq!(t.file.pictures[0].picture_type, 3);
        assert_eq!(t.file.pictures[0].mime, "image/jpeg");
        assert_eq!(t.file.pictures[0].desc, b"c.jpg");
        assert_eq!(t.pictures[0], b"\xff\xd8\xff\xe0");
    }

    /// MusicBrainz Picard's multi-valued artist tags keep their names, one comment per value: ID3v2 `TXXX:ARTISTS`
    /// and `TXXX:ALBUMARTISTS`, APEv2 `Artists`, MP4 `----:com.apple.iTunes:ARTISTS`.
    #[test]
    fn picard_artist_lists() {
        let syncsafe =
            |n: usize| [(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f];
        let mut frames = Vec::new();
        for (desc, value) in [("Artists", "A\0B"), ("ALBUMARTISTS", "C\0D")] {
            let mut data = vec![3u8];
            data.extend_from_slice(desc.as_bytes());
            data.push(0);
            data.extend_from_slice(value.as_bytes());
            frames.extend_from_slice(b"TXXX");
            frames.extend_from_slice(&syncsafe(data.len()));
            frames.extend_from_slice(&[0, 0]);
            frames.extend_from_slice(&data);
        }
        let mut tag = b"ID3\x04\x00\x00".to_vec();
        tag.extend_from_slice(&syncsafe(frames.len()));
        tag.extend_from_slice(&frames);
        let mut t = Tags::empty();
        add_id3(&mut t, &parse_id3_bytes(&tag).unwrap().unwrap());
        let want: Vec<Vec<u8>> = ["ARTISTS=A", "ARTISTS=B", "ALBUMARTISTS=C", "ALBUMARTISTS=D"]
            .iter()
            .map(|c| c.as_bytes().to_vec())
            .collect();
        assert_eq!(t.file.comments, want);

        assert_eq!(ape_name(&"Artists".to_uppercase()), "ARTISTS");
        assert_eq!(ape_name("ALBUMARTISTS"), "ALBUMARTISTS");
        let ident = lofty::mp4::AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: "ARTISTS".into() };
        assert_eq!(mp4_name(&ident).as_deref(), Some("ARTISTS"));
    }
}
