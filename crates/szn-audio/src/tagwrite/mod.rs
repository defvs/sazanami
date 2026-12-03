//! Writing tag fixes into audio files (SPEC §12).
//!
//! [`write`] makes a copy of a file with some of its tags changed: only the names whose values differ from the
//! file's present tags. Every other tag, the pictures and the audio bytes stay as they were. FLAC (its
//! VORBIS_COMMENT block) and the APEv2 tag of WavPack, APE, TAK and TTA files are rewritten here; WAV (RIFF INFO and
//! ID3v2), AIFF (text chunks and ID3v2) and MP4 (`ilst`) through lofty. The copy is read back before it is kept: its
//! tags must be the ones asked for, and its pictures the old ones. Checking the audio (its PCM hash) is the caller's
//! part, since only the caller knows the tracks cut from the file.

mod apev2;
mod flac;
mod native;

use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

use szn_model::{FileRef, Result};

use crate::analyzer::{self, Analyzer};
use crate::comments;
use crate::decode::Kind;
use crate::source;
use crate::{enc, unsupported};

/// Whether tags can be written into this file; `Err` says why not, as a plain sentence.
pub fn writable(analyzer: &Analyzer, file: &FileRef) -> std::result::Result<(), String> {
    let kind = match analyzer::detect(file) {
        Ok(Some(k)) => k,
        Ok(None) => return Err("This is not an audio file.".into()),
        Err(e) => return Err(format!("This file cannot be read: {e}.")),
    };
    let unreadable = |e: szn_model::Error| format!("This file cannot be read: {e}.");
    match kind {
        // These look at the start of the file only: a deflated ZIP member is inflated as far as that.
        Kind::Flac => source::read_with(file, |r| Ok(flac::check(r))).map_err(unreadable)?,
        Kind::Wav => source::read_with(file, |r| Ok(native::check_wav(r))).map_err(unreadable)?,
        Kind::Aiff | Kind::Mp4 => Ok(()),
        Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => {
            let mut o = source::open(&analyzer.config, file).map_err(unreadable)?;
            apev2::check(&mut *o.reader, o.len)
        }
    }
}

/// [`writable`] for a local file, read from its start.
fn check(kind: Kind, f: &mut File, len: u64) -> std::result::Result<(), String> {
    match kind {
        Kind::Flac => flac::check(&mut BufReader::new(f)),
        Kind::Wav => native::check_wav(f),
        Kind::Aiff | Kind::Mp4 => Ok(()),
        Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => apev2::check(f, len),
    }
}

/// Writes a copy of the local file `src` to `dst` (which must not exist yet) whose comments (SPEC §5, mapped as SPEC
/// §12 says for formats other than FLAC) read back as `new`: the names whose values differ from `src`'s are
/// replaced, nothing else changes. `dst` is flushed to disk; it is removed again when anything fails, including the
/// read-back check.
pub fn write(analyzer: &Analyzer, src: &Path, dst: &Path, new: &[Vec<u8>]) -> Result<()> {
    let file = FileRef::Path(src.to_path_buf());
    let kind = analyzer::detect(&file)?.ok_or_else(|| unsupported("not an audio file"))?;
    {
        let mut f = File::open(src)?;
        let len = f.metadata()?.len();
        check(kind, &mut f, len).map_err(unsupported)?;
    }
    let old = analyzer::read_tags(analyzer, &file)?;
    let set = set_of(&comments::changed_names(&old.file.comments, new), new);
    let result = (|| {
        match kind {
            Kind::Flac => flac::write(src, dst, &set)?,
            Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => apev2::write(src, dst, &set)?,
            Kind::Wav | Kind::Aiff | Kind::Mp4 => {
                copy_new(src, dst)?;
                native::write(kind, dst, &set)?;
            }
        }
        let back = analyzer::read_tags(analyzer, &FileRef::Path(dst.to_path_buf()))?;
        let differ = comments::changed_names(&back.file.comments, new);
        if !differ.is_empty() {
            return Err(enc(format!(
                "the {} file's tags read back differ from the fixes ({})",
                kind.name(),
                differ.join(", ")
            )));
        }
        if back.file.pictures != old.file.pictures || back.pictures != old.pictures {
            return Err(enc(format!("the {} file's pictures changed on writing its tags", kind.name())));
        }
        if back.file.vendor != old.file.vendor || back.file.cuesheet != old.file.cuesheet {
            return Err(enc("the FLAC file's vendor string or cue sheet changed on writing its tags"));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    result
}

/// For each changed name: the name as `new` spells it and its values there, in order (none: the name goes).
fn set_of(changed: &[String], new: &[Vec<u8>]) -> Vec<(String, Vec<Vec<u8>>)> {
    changed
        .iter()
        .map(|n| {
            let mine: Vec<&Vec<u8>> = new.iter().filter(|c| comments::name(c).as_deref() == Some(n)).collect();
            let spelled = mine
                .first()
                .map(|c| String::from_utf8_lossy(&c[..c.len() - comments::value(c).len() - 1]).into_owned())
                .unwrap_or_else(|| n.clone());
            (spelled, mine.into_iter().map(|c| comments::value(c).to_vec()).collect())
        })
        .collect()
}

/// Creates `dst` (which must not exist) for writing.
fn create(dst: &Path) -> Result<BufWriter<File>> {
    Ok(BufWriter::with_capacity(1 << 20, OpenOptions::new().write(true).create_new(true).open(dst)?))
}

/// Flushes a written copy to disk.
fn finish(out: BufWriter<File>) -> Result<()> {
    let f = out.into_inner().map_err(|e| e.into_error())?;
    f.sync_all()?;
    Ok(())
}

/// Copies `src` to a new file `dst`.
fn copy_new(src: &Path, dst: &Path) -> Result<()> {
    let mut out = create(dst)?;
    std::io::copy(&mut File::open(src)?, &mut out)?;
    out.flush()?;
    finish(out)
}

/// The values of a tag as text (fixes are UTF-8; anything else is read lossily).
fn text(v: &[u8]) -> String {
    String::from_utf8_lossy(v).into_owned()
}

#[cfg(test)]
mod tests;
