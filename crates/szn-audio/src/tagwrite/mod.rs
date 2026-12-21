//! Writing tag fixes into audio files (SPEC §12).
//!
//! [`write`] makes a copy of a file with some of its tags changed: only the names whose values differ from the
//! file's present tags. Every other tag, the pictures and the audio bytes stay as they were. FLAC (its
//! VORBIS_COMMENT block), the APEv2 tag of WavPack, APE, TAK and TTA files, and the chunks of WAV (RIFF INFO and
//! ID3v2) and AIFF (text chunks and ID3v2) files are rewritten here, the ID3v2 tag written by lofty; MP4 (`ilst`)
//! through lofty. The copy is read back before it is kept: its tags must be the ones asked for, and its pictures the
//! old ones; a WAV or AIFF file's ID3v2 tags must keep every frame outside the names edited, or the file takes no
//! tags ([`Written::NotWritable`]). Checking the audio (its PCM hash) is the caller's part, since only the caller
//! knows the tracks cut from the file.

mod apev2;
mod flac;
mod id3keep;
pub(crate) mod iff;
pub(crate) mod inflate;
mod native;

use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

use szn_model::{FileRef, Result};
use szn_sys::vfs;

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
        // This looks at the start of the file only: a deflated ZIP member is inflated as far as that.
        Kind::Flac => source::read_with(file, |r| Ok(flac::check(r))).map_err(unreadable)?,
        Kind::Wav | Kind::Aiff => {
            // A plain file or a stored ZIP member is looked at whole; a deflated member, its header only (the rest
            // on writing).
            match source::open_seekable(file).map_err(unreadable)? {
                Some((mut r, _)) => iff::check(&mut r, kind).map_err(unreadable)??,
                None => source::read_with(file, |r| {
                    let mut head = [0u8; 12];
                    let n = if r.read_exact(&mut head).is_ok() { 12 } else { 0 };
                    Ok(iff::check_head(&head[..n], kind))
                })
                .map_err(unreadable)??,
            }
            // Its ID3v2 tags are written anew on their own first, to see that lofty keeps every frame (a tag lofty
            // cannot read or write through loses them too).
            let tags = id3keep::tags_of(kind, file).map_err(unreadable)?;
            if id3keep::keeps(kind, &tags) { Ok(()) } else { Err(id3keep::LOST.into()) }
        }
        Kind::Mp4 => Ok(()),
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
        // `iff::write` looks at WAV and AIFF files.
        Kind::Wav | Kind::Aiff | Kind::Mp4 => Ok(()),
        Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => apev2::check(f, len),
    }
}

/// What [`write`] made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Written {
    /// `dst` holds the copy.
    Copy,
    /// Nothing (`dst` does not exist): the file takes no tags, for the reason given as [`writable`] gives it. Found
    /// on writing: an ID3v2 tag rewritten would lose frames outside the names edited, a WAV or AIFF file whose chunks
    /// are not as the writer takes them, or an edit the format cannot hold (a value for a name held in an ID3v2 link
    /// frame, an MP4 track number that is not a number).
    NotWritable(String),
}

/// Writes a copy of the local file `src` to `dst` (which must not exist yet) whose comments (SPEC §5, mapped as SPEC
/// §12 says for formats other than FLAC) read back as `new`: the names whose values differ from `src`'s are
/// replaced, nothing else changes. `dst` is flushed to disk; it is removed again when anything fails, including the
/// read-back check, and when the file turns out to take no tags ([`Written::NotWritable`]).
pub fn write(analyzer: &Analyzer, src: &Path, dst: &Path, new: &[Vec<u8>]) -> Result<Written> {
    let file = FileRef::Path(src.to_path_buf());
    let kind = analyzer::detect(&file)?.ok_or_else(|| unsupported("not an audio file"))?;
    {
        let mut f = vfs::open(src)?;
        let len = f.metadata()?.len();
        check(kind, &mut f, len).map_err(unsupported)?;
    }
    let old = analyzer::read_tags(analyzer, &file)?;
    let changed = comments::changed_names(&old.file.comments, new);
    let set = set_of(&changed, new);
    let result = (|| {
        match kind {
            Kind::Flac => flac::write(src, dst, &set)?,
            Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => apev2::write(src, dst, &set)?,
            Kind::Wav | Kind::Aiff | Kind::Mp4 => {
                let written = if kind == Kind::Mp4 {
                    copy_new(src, dst).and_then(|()| native::write(kind, dst, &set))
                } else {
                    iff::write(kind, src, dst, &set)
                };
                if let Err(e) = written {
                    // A file or an edit the writer does not take: this file is left as it is.
                    if let szn_model::Error::Unsupported(why) = e {
                        return Ok(Written::NotWritable(why));
                    }
                    // An ID3v2 tag lofty cannot write through: the file takes no tags, as `writable` finds.
                    if kind != Kind::Mp4 && !id3keep::keeps(kind, &id3keep::tags_at(kind, src)?) {
                        return Ok(Written::NotWritable(id3keep::LOST.into()));
                    }
                    return Err(e);
                }
            }
        }
        if matches!(kind, Kind::Wav | Kind::Aiff)
            && !id3keep::lost(&id3keep::tags_at(kind, src)?, &id3keep::tags_at(kind, dst)?, &changed).is_empty()
        {
            return Ok(Written::NotWritable(id3keep::LOST.into()));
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
        Ok(Written::Copy)
    })();
    if !matches!(result, Ok(Written::Copy)) {
        let _ = vfs::remove_file(dst);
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
    Ok(BufWriter::with_capacity(1 << 20, vfs::create_new(dst)?))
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
    std::io::copy(&mut vfs::open(src)?, &mut out)?;
    out.flush()?;
    finish(out)
}

/// The values of a tag as text (fixes are UTF-8; anything else is read lossily).
fn text(v: &[u8]) -> String {
    String::from_utf8_lossy(v).into_owned()
}

#[cfg(test)]
mod tests;
