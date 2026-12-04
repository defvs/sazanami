//! FLAC: the VORBIS_COMMENT block is rebuilt with the changed names; an ID3v2 tag before `fLaC`, every other
//! metadata block (pictures, padding, seek table, cue sheet, application blocks) and the audio frames are copied as
//! they are.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use szn_model::Result;

use crate::comments;
use crate::flacmeta::{self, Block, Keep, VORBIS_COMMENT, VorbisComment};

/// `r` reads the file from its start.
pub(super) fn check(r: &mut dyn Read) -> std::result::Result<(), String> {
    let meta = flacmeta::read_meta(r, Keep::StreamInfo).map_err(|e| format!("This FLAC file cannot be read: {e}."))?;
    if meta.blocks.iter().filter(|b| b.kind == VORBIS_COMMENT).count() > 1 {
        return Err("This FLAC file has more than one VORBIS_COMMENT block.".into());
    }
    Ok(())
}

pub(super) fn write(src: &Path, dst: &Path, set: &[(String, Vec<Vec<u8>>)]) -> Result<()> {
    let mut raw = File::open(src)?;
    let mut head = [0u8; 10];
    let id3 = match raw.read_exact(&mut head) {
        Ok(()) => flacmeta::id3v2_len(&head).unwrap_or(0),
        Err(_) => 0,
    };
    raw.seek(SeekFrom::Start(0))?;
    let meta = flacmeta::read_meta(&mut BufReader::new(&mut raw), Keep::All)?;
    let mut blocks = meta.blocks;
    match blocks.iter().position(|b| b.kind == VORBIS_COMMENT) {
        Some(i) => {
            let mut vc = VorbisComment::parse(&blocks[i].data)?;
            vc.comments = comments::replace(&vc.comments, set);
            blocks[i].data = vc.to_bytes();
        }
        None => {
            let vc = VorbisComment { vendor: Vec::new(), comments: comments::replace(&[], set) };
            blocks.insert(0, Block { kind: VORBIS_COMMENT, data: vc.to_bytes() });
        }
    }
    let header = flacmeta::write_header(&meta.streaminfo_raw, &blocks)?;
    let mut out = super::create(dst)?;
    raw.seek(SeekFrom::Start(0))?;
    std::io::copy(&mut (&mut raw).take(id3), &mut out)?;
    out.write_all(&header)?;
    raw.seek(SeekFrom::Start(meta.audio_offset))?;
    std::io::copy(&mut raw, &mut out)?;
    out.flush()?;
    super::finish(out)
}
