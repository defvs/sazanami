//! The "raw audio bytes" key of a library file (DESIGN, Library): a hash of exactly the bytes its decoded audio
//! depends on, so that the library index can map it to the file's `pcm_id` and skip the decode after a tag edit.
//!
//! What is hashed, after the format's name:
//! - FLAC: the STREAMINFO block and every byte after the last metadata block (the frames, and anything after them).
//! - WAV and AIFF: the PCM layout read from the header (container bytes, valid bits, channels, byte order, frames,
//!   the format of `S`) and the sample bytes the decoder reads.
//! - WavPack, APE, TAK, TTA: the file without an ID3v2 tag at its start and without an ID3v1 and an APEv2 tag at
//!   its end. Only plain files and stored ZIP members (the end must be found without unpacking).
//! - MP4 (ALAC): none (the tags sit in the same box tree as the sample tables).
//!
//! Two files with the same key decode to the same samples. The key does not cover an embedded cue sheet (FLAC
//! CUESHEET, a CUESHEET tag): image tracks are found again from the tags.

use std::io::{self, Read, Seek, SeekFrom};

use szn_model::{FileRef, Result};

use crate::analyzer::detect;
use crate::decode::{Kind, riff};
use crate::flacmeta::{self, Keep};
use crate::pcm;
use crate::source::{self, ReadSeek};

const CONTEXT: &str = "sazanami 2026 raw audio key v1";

/// The raw audio key of a file, or `None` for a format without one (MP4, a deflated ZIP member of an ffmpeg
/// format, a WAV or AIFF file v1 refuses, or a file that is not audio).
pub fn raw_audio_key(file: &FileRef) -> Result<Option<[u8; 32]>> {
    let Some(kind) = detect(file)? else { return Ok(None) };
    let mut h = blake3::Hasher::new_derive_key(CONTEXT);
    h.update(kind.name().as_bytes());
    h.update(&[0]);
    let done = match kind {
        Kind::Flac => source::read_with(file, |r| {
            let meta = flacmeta::read_meta(r, Keep::StreamInfo)?;
            h.update(&meta.streaminfo_raw);
            io::copy(r, &mut h)?;
            Ok(true)
        })?,
        Kind::Wav | Kind::Aiff => source::read_with(file, |r| {
            let ph = if kind == Kind::Wav { riff::wav_header(r)? } else { riff::aiff_header(r)? };
            let Ok(format) = &ph.format else { return Ok(false) };
            h.update(&pcm::header(format));
            h.update(&(ph.container_bytes as u64).to_le_bytes());
            h.update(&ph.bits.to_le_bytes());
            h.update(&ph.channels.to_le_bytes());
            h.update(&[u8::from(ph.big_endian)]);
            h.update(&ph.frames.to_le_bytes());
            let n = ph.frames * u64::from(ph.channels) * ph.container_bytes as u64;
            if io::copy(&mut r.take(n), &mut h)? != n {
                return Err(crate::enc("audio data cut short"));
            }
            Ok(true)
        })?,
        Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => match source::open_seekable(file)? {
            Some((mut r, len)) => {
                let (a, b) = core_range(&mut *r, len)?;
                h.update(&(b - a).to_le_bytes());
                r.seek(SeekFrom::Start(a))?;
                if io::copy(&mut (&mut r).take(b - a), &mut h)? != b - a {
                    return Err(crate::enc("file cut short"));
                }
                true
            }
            None => false,
        },
        Kind::Mp4 => false,
    };
    Ok(done.then(|| *h.finalize().as_bytes()))
}

/// The bytes of a file between an ID3v2 tag at its start and ID3v1 and APEv2 tags at its end.
fn core_range(r: &mut dyn ReadSeek, len: u64) -> Result<(u64, u64)> {
    let mut start = 0;
    let mut head = [0u8; 10];
    if len >= 10 {
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut head)?;
        if let Some(n) = flacmeta::id3v2_len(&head) {
            start = n.min(len);
        }
    }
    let mut end = len;
    if end >= start + 128 {
        let mut b = [0u8; 3];
        r.seek(SeekFrom::Start(end - 128))?;
        r.read_exact(&mut b)?;
        if &b == b"TAG" {
            end -= 128;
        }
    }
    if end >= start + 32 {
        let mut f = [0u8; 32];
        r.seek(SeekFrom::Start(end - 32))?;
        r.read_exact(&mut f)?;
        if &f[..8] == b"APETAGEX" {
            let size = u64::from(u32::from_le_bytes(f[12..16].try_into().unwrap()));
            let flags = u32::from_le_bytes(f[20..24].try_into().unwrap());
            let whole = size + if flags & (1 << 31) != 0 { 32 } else { 0 };
            if size >= 32 && whole <= end - start {
                end -= whole;
            }
        }
    }
    Ok((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::encode_stream;
    use crate::flacmeta::{Block, VORBIS_COMMENT};
    use szn_model::PcmFormat;

    fn write(dir: &std::path::Path, name: &str, bytes: &[u8]) -> FileRef {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        FileRef::Path(p)
    }

    fn wav(samples: &[i16], extra: &[u8]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes());
        fmt.extend_from_slice(&44100u32.to_le_bytes());
        fmt.extend_from_slice(&(44100u32 * 4).to_le_bytes());
        fmt.extend_from_slice(&4u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        let mut body = b"WAVE".to_vec();
        body.extend_from_slice(b"fmt ");
        body.extend_from_slice(&16u32.to_le_bytes());
        body.extend_from_slice(&fmt);
        body.extend_from_slice(extra);
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&data);
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn tag_edits_keep_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let format = PcmFormat { rate: 44100, bits: 16, channels: 2 };
        let samples: Vec<i32> = (0..20000).map(|i| ((i * 37) % 3000) - 1500).collect();
        let plain = encode_stream(format, &samples).unwrap();
        let si: [u8; 34] = plain[8..42].try_into().unwrap();
        let frames = &plain[42..];
        let tagged = |comment: &[u8], pad: usize| {
            let blocks = vec![
                Block { kind: VORBIS_COMMENT, data: comment.to_vec() },
                Block { kind: flacmeta::PADDING, data: vec![0; pad] },
            ];
            let mut f = flacmeta::write_header(&si, &blocks).unwrap();
            f.extend_from_slice(frames);
            f
        };
        let k0 = raw_audio_key(&write(dir.path(), "a.flac", &plain)).unwrap().unwrap();
        let k1 = raw_audio_key(&write(dir.path(), "b.flac", &tagged(b"x", 10))).unwrap().unwrap();
        let k2 = raw_audio_key(&write(dir.path(), "c.flac", &tagged(b"yyyy", 300))).unwrap().unwrap();
        assert_eq!(k0, k1);
        assert_eq!(k0, k2);
        let mut changed = tagged(b"x", 10);
        let n = changed.len();
        changed[n - 100] ^= 1;
        assert_ne!(raw_audio_key(&write(dir.path(), "d.flac", &changed)).unwrap().unwrap(), k0);
        // An ID3v2 tag in front.
        let mut id3 = b"ID3\x04\x00\x00\x00\x00\x00\x05hello".to_vec();
        id3.extend_from_slice(&plain);
        assert_eq!(raw_audio_key(&write(dir.path(), "e.flac", &id3)).unwrap().unwrap(), k0);

        let s16: Vec<i16> = (0..2000).map(|i| (i * 13) as i16).collect();
        let w0 = raw_audio_key(&write(dir.path(), "a.wav", &wav(&s16, &[]))).unwrap().unwrap();
        let list = b"LIST\x08\x00\x00\x00INFOabcd";
        let w1 = raw_audio_key(&write(dir.path(), "b.wav", &wav(&s16, list))).unwrap().unwrap();
        assert_eq!(w0, w1);
        assert_ne!(w0, k0);
        let mut s2 = s16.clone();
        s2[1999] ^= 1;
        assert_ne!(raw_audio_key(&write(dir.path(), "c.wav", &wav(&s2, &[]))).unwrap().unwrap(), w0);
    }

    #[test]
    fn trailers_are_cut() {
        let mut core = b"wvpk".to_vec();
        core.extend((0..5000u32).map(|i| (i * 7) as u8));
        let mut ape = Vec::new();
        let items = b"\x01\x00\x00\x00\x00\x00\x00\x00A\x00x";
        let footer = |header: bool| {
            let mut f = b"APETAGEX".to_vec();
            f.extend_from_slice(&2000u32.to_le_bytes());
            f.extend_from_slice(&((items.len() + 32) as u32).to_le_bytes());
            f.extend_from_slice(&1u32.to_le_bytes());
            f.extend_from_slice(&(if header { 1u32 << 31 } else { 0 } | (1 << 30)).to_le_bytes());
            f.extend_from_slice(&[0; 8]);
            f
        };
        ape.extend_from_slice(&footer(true));
        ape.extend_from_slice(items);
        ape.extend_from_slice(&footer(true));
        let mut id3v1 = b"TAG".to_vec();
        id3v1.resize(128, b' ');
        let id3v2 = b"ID3\x03\x00\x00\x00\x00\x00\x03abc".to_vec();
        for (pre, post) in [(&[][..], &[][..]), (&id3v2[..], &ape[..]), (&[][..], &id3v1[..])] {
            let mut f = pre.to_vec();
            f.extend_from_slice(&core);
            f.extend_from_slice(post);
            assert_eq!(
                core_range(&mut io::Cursor::new(&f), f.len() as u64).unwrap(),
                (pre.len() as u64, (pre.len() + core.len()) as u64)
            );
        }
        let mut both = core.clone();
        both.extend_from_slice(&ape);
        both.extend_from_slice(&id3v1);
        assert_eq!(core_range(&mut io::Cursor::new(&both), both.len() as u64).unwrap(), (0, core.len() as u64));
    }
}
