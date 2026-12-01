//! A fake `AudioAnalyzer` and synthetic rips for the importer tests.
//!
//! A fake audio file is `FAKE`, a u32 LE length, that many bytes of tag lines (`KEY=value\n`), then 16-bit stereo
//! PCM. `pcm_id` is BLAKE3 of the slice's sample bytes (the real one hashes a header too, which changes nothing
//! here); CRCs and AccurateRip values follow SPEC §3.

use std::io::Read;
use std::path::Path;

use szn_model::audio::{
    AccurateRip, AudioAnalyzer, AudioProbe, CdTrackPosition, CdValues, EmbeddedChecksum, FileAnalysis, FileRef,
    PcmFormat, TrackAudioFacts, TrackSlice,
};
use szn_model::release::{OrigFile, TagsFile};
use szn_model::{Error, PcmId, Result};

pub struct Fake;

fn bytes_of(file: &FileRef) -> Result<Vec<u8>> {
    match file {
        FileRef::Path(p) => Ok(std::fs::read(p)?),
        FileRef::ZipMember { zip, raw_name } => {
            let mut a = zip::ZipArchive::new(std::fs::File::open(zip)?).map_err(|e| Error::Invalid(e.to_string()))?;
            let i = a.index_for_name_raw(raw_name).ok_or_else(|| Error::Invalid("no such member".into()))?;
            let mut m = a.by_index(i).map_err(|e| Error::Invalid(e.to_string()))?;
            let mut b = Vec::new();
            m.read_to_end(&mut b)?;
            Ok(b)
        }
    }
}

/// Splits a fake file into its tag lines and PCM bytes.
fn split(b: &[u8]) -> Result<(Vec<Vec<u8>>, &[u8])> {
    if b.len() < 8 || &b[..4] != b"FAKE" {
        return Err(Error::Unsupported("not a fake audio file".into()));
    }
    let n = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
    let tags = b[8..8 + n].split(|&c| c == b'\n').filter(|l| !l.is_empty()).map(<[u8]>::to_vec).collect();
    Ok((tags, &b[8 + n..]))
}

/// A fake audio file.
pub fn fake_file(tags: &[&str], pcm: &[u8]) -> Vec<u8> {
    let t: String = tags.iter().map(|t| format!("{t}\n")).collect();
    let mut out = b"FAKE".to_vec();
    out.extend_from_slice(&(t.len() as u32).to_le_bytes());
    out.extend_from_slice(t.as_bytes());
    out.extend_from_slice(pcm);
    out
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// CD values of 16-bit stereo sample bytes (SPEC §3).
pub fn cd_values(s: &[u8], position: Option<CdTrackPosition>) -> CdValues {
    let skip: Vec<u8> = s.chunks(2).filter(|c| c != &[0, 0]).flatten().copied().collect();
    let ar = position.map(|p| {
        let n = (s.len() / 4) as u64;
        let lo = if p.first_audio { 2940 } else { 1 };
        let hi = if p.last_audio { n.saturating_sub(2940) } else { n };
        let (mut ar1, mut ar2) = (0u32, 0u32);
        for i in lo..=hi {
            let w = u64::from(u32::from_le_bytes(s[(i as usize - 1) * 4..i as usize * 4].try_into().unwrap()));
            let p = w * i;
            ar1 = ar1.wrapping_add(p as u32);
            ar2 = ar2.wrapping_add((p as u32).wrapping_add((p >> 32) as u32));
        }
        AccurateRip { position: p, ar1, ar2 }
    });
    CdValues { crc32: crc32(s), crc32_skip_zero: crc32(&skip), ar }
}

fn tags_of(lines: &[Vec<u8>]) -> TagsFile {
    TagsFile {
        path: None,
        disc: None,
        n: None,
        vendor: b"fake".to_vec(),
        comments: lines.iter().filter(|l| !l.starts_with(b"X-")).cloned().collect(),
        pictures: Vec::new(),
        cuesheet: None,
    }
}

impl AudioAnalyzer for Fake {
    fn probe(&self, file: &FileRef) -> Result<AudioProbe> {
        let b = bytes_of(file)?;
        let (lines, pcm) = split(&b)?;
        let format = if lines.iter().any(|l| l == b"X-UNSUPPORTED") {
            Err("20-bit samples".to_owned())
        } else {
            Ok(PcmFormat::CD)
        };
        Ok(AudioProbe { format, frames: Some(pcm.len() as u64 / 4), tags: tags_of(&lines) })
    }

    fn analyze(&self, file: &FileRef, slices: &[TrackSlice]) -> Result<FileAnalysis> {
        let b = bytes_of(file)?;
        let (lines, pcm) = split(&b)?;
        let frames = pcm.len() as u64 / 4;
        let mut tracks = Vec::new();
        for s in slices {
            let end = s.end.unwrap_or(frames);
            if s.start > end || end > frames {
                return Err(Error::Invalid("slice outside the file".into()));
            }
            let bytes = &pcm[s.start as usize * 4..end as usize * 4];
            tracks.push(TrackAudioFacts {
                pcm_id: PcmId(*blake3::hash(bytes).as_bytes()),
                format: PcmFormat::CD,
                frames: end - s.start,
                md5: [0; 16],
                cd: s.cd.then(|| cd_values(bytes, s.ar_position)),
            });
        }
        let checksum =
            if lines.iter().any(|l| l == b"X-BADMD5") { EmbeddedChecksum::Mismatch } else { EmbeddedChecksum::Match };
        Ok(FileAnalysis {
            format: PcmFormat::CD,
            frames,
            orig: OrigFile { size: b.len() as u64, blake3: *blake3::hash(&b).as_bytes() },
            checksum,
            tracks,
        })
    }

    fn embedded_picture(&self, _file: &FileRef, _index: u32) -> Result<Vec<u8>> {
        Err(Error::Invalid("no picture".into()))
    }

    fn thumbnail(&self, image: &[u8]) -> Result<Vec<u8>> {
        let mut t = b"thumb:".to_vec();
        t.extend_from_slice(&image[..image.len().min(8)]);
        Ok(t)
    }
}

/// Deterministic noise: 16-bit stereo sample bytes for `frames` frames, a few zero samples included.
pub fn noise(seed: u32, frames: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    let mut out = Vec::with_capacity(frames * 4);
    for i in 0..frames * 2 {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let v = if i % 97 == 0 { 0 } else { (x >> 16) as u16 };
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// A ZIP with stored members and the given raw names; `utf8` sets the language encoding flag. Names ending in `/`
/// are folders.
pub fn zip_stored(members: &[(&[u8], bool, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, utf8, data) in members {
        let offset = out.len() as u32;
        let flags: u16 = if utf8 { 0x800 } else { 0 };
        let crc = crc32(data);
        let head = |sig: u32, central: bool| {
            let mut h = Vec::new();
            h.extend_from_slice(&sig.to_le_bytes());
            if central {
                h.extend_from_slice(&20u16.to_le_bytes());
            }
            h.extend_from_slice(&20u16.to_le_bytes());
            h.extend_from_slice(&flags.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // stored
            h.extend_from_slice(&0u32.to_le_bytes()); // time, date
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // extra
            if central {
                h.extend_from_slice(&0u16.to_le_bytes()); // comment
                h.extend_from_slice(&0u16.to_le_bytes()); // disk
                h.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
                let ext: u32 = if name.ends_with(b"/") { 0x10 } else { 0 };
                h.extend_from_slice(&ext.to_le_bytes());
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name);
            h
        };
        out.extend(head(0x0403_4b50, false));
        out.extend_from_slice(data);
        central.extend(head(0x0201_4b50, true));
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(members.len() as u16).to_le_bytes());
    out.extend_from_slice(&(members.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Writes `bytes` to `dir/name` and returns the path.
pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}
