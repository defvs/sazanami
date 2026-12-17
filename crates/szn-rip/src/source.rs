//! The files of a release folder or ZIP: listed with decoded names (ZIP names keep their raw bytes), read and hashed.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};

use szn_model::audio::FileRef;
use szn_sys::vfs;
use zip::ZipArchive;

use crate::zipname::{self, MemberName, RawName, Refused};

/// One file of the release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Decoded path relative to the release root (below the ZIP's top folder when it has one), `/` separators,
    /// before name mapping.
    pub path: String,
    /// Where the bytes are.
    pub file: FileRef,
    /// Size in bytes.
    pub size: u64,
}

/// What listing a folder or ZIP gives.
#[derive(Debug)]
pub struct Listing {
    /// The release folder's name, or the ZIP's name without `.zip`, before name mapping.
    pub folder: String,
    /// For a ZIP: its file name and its single top folder, if every member is below one.
    pub zip: Option<(String, Option<String>)>,
    /// The files, sorted by path.
    pub entries: Vec<Entry>,
    /// ZIP members refused (absolute or `..` names) or left out (encrypted, symbolic links, `__MACOSX`), with the
    /// reason.
    pub left_out: Vec<(String, String)>,
    /// The encoding of ZIP names without the UTF-8 flag, when not ASCII.
    pub name_encoding: Option<&'static str>,
}

/// An open release source.
pub struct Source {
    zip: Option<(PathBuf, ZipArchive<BufReader<File>>)>,
}

impl Source {
    /// Lists `path`: a folder (recursively; symbolic links are left out) or a ZIP file.
    pub fn open(path: &Path) -> io::Result<(Source, Listing)> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if vfs::is_dir(path) {
            let mut files = Vec::new();
            walk(path, path, &mut files)?;
            let raws: Vec<(Vec<u8>, bool)> = files.iter().map(|(rel, _, _)| folder_name(rel)).collect();
            let names =
                zipname::decode_names(&raws.iter().map(|(raw, utf8)| RawName { raw, utf8: *utf8 }).collect::<Vec<_>>());
            let mut entries = Vec::new();
            let mut left_out = Vec::new();
            for ((_, abs, size), n) in files.into_iter().zip(names.names) {
                match n {
                    Ok(m) => entries.push(Entry { path: m.path(), file: FileRef::Path(abs), size }),
                    Err(r) => left_out.push((r.shown, r.reason.to_string())),
                }
            }
            entries.sort_by(|a, b| a.path.cmp(&b.path));
            let enc = (names.legacy != "ASCII" && names.legacy != "UTF-8").then_some(names.legacy);
            return Ok((
                Source { zip: None },
                Listing { folder: name, zip: None, entries, left_out, name_encoding: enc },
            ));
        }
        let mut za = ZipArchive::new(BufReader::new(vfs::open(path)?)).map_err(io::Error::other)?;
        struct Raw {
            raw: Vec<u8>,
            utf8: bool,
            dir: bool,
            size: u64,
            skip: Option<&'static str>,
        }
        let mut raws = Vec::with_capacity(za.len());
        for i in 0..za.len() {
            let f = za.by_index_raw(i).map_err(io::Error::other)?;
            let skip = if f.encrypted() {
                Some("encrypted")
            } else if f.is_symlink() {
                Some("a symbolic link")
            } else {
                None
            };
            raws.push(Raw {
                raw: f.name_raw().to_vec(),
                utf8: f.flags().as_u16() & 0x800 != 0,
                dir: f.is_dir(),
                size: f.size(),
                skip,
            });
        }
        let names =
            zipname::decode_names(&raws.iter().map(|r| RawName { raw: &r.raw, utf8: r.utf8 }).collect::<Vec<_>>());
        let mut kept: Vec<(MemberName, u64)> = Vec::new();
        let mut left_out = Vec::new();
        for (r, n) in raws.iter().zip(names.names) {
            match n {
                Err(Refused { shown, reason, .. }) => left_out.push((shown, reason.to_string())),
                Ok(m) if r.dir || m.dir => {}
                Ok(m) if m.components[0] == "__MACOSX" => left_out.push((m.path(), "macOS metadata".into())),
                Ok(m) => match r.skip {
                    Some(why) => left_out.push((m.path(), why.into())),
                    None => kept.push((m, r.size)),
                },
            }
        }
        let root = kept
            .first()
            .map(|(m, _)| m.components[0].clone())
            .filter(|top| kept.iter().all(|(m, _)| m.components.len() > 1 && &m.components[0] == top));
        let skip = usize::from(root.is_some());
        let zip_path = path.to_path_buf();
        let mut entries: Vec<Entry> = kept
            .into_iter()
            .map(|(m, size)| Entry {
                path: m.components[skip..].join("/"),
                file: FileRef::ZipMember { zip: zip_path.clone(), raw_name: m.raw },
                size,
            })
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let folder = match name.len().checked_sub(4) {
            Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".zip") => name[..i].to_owned(),
            _ => name.clone(),
        };
        let enc = (names.legacy != "ASCII" && names.legacy != "UTF-8").then_some(names.legacy);
        Ok((
            Source { zip: Some((zip_path, za)) },
            Listing { folder, zip: Some((name, root)), entries, left_out, name_encoding: enc },
        ))
    }

    /// Reads a file of the release.
    pub fn read(&mut self, file: &FileRef) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.with_reader(file, |r| r.read_to_end(&mut out).map(|_| ()))?;
        Ok(out)
    }

    /// BLAKE3 and size of a file of the release, read in a stream.
    pub fn hash(&mut self, file: &FileRef) -> io::Result<([u8; 32], u64)> {
        let mut h = blake3::Hasher::new();
        let mut n = 0;
        self.with_reader(file, |r| {
            n = io::copy(r, &mut h)?;
            Ok(())
        })?;
        Ok((*h.finalize().as_bytes(), n))
    }

    fn with_reader(&mut self, file: &FileRef, f: impl FnOnce(&mut dyn Read) -> io::Result<()>) -> io::Result<()> {
        match file {
            FileRef::Path(p) => f(&mut BufReader::new(vfs::open(p)?)),
            FileRef::ZipMember { zip, raw_name } => {
                let Some((_, za)) = self.zip.as_mut().filter(|(p, _)| p == zip) else {
                    return Err(io::Error::other("member of another ZIP"));
                };
                // `by_name_raw` would give the compressed bytes: look the raw name up, then read decompressed.
                let i = za.index_for_name_raw(raw_name).ok_or_else(|| io::Error::other("no such ZIP member"))?;
                let mut m = za.by_index(i).map_err(io::Error::other)?;
                f(&mut m)
            }
        }
    }
}

/// Every regular file below `dir`, as (path relative to `root`, absolute path, size). Symbolic links are skipped.
fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, PathBuf, u64)>) -> io::Result<()> {
    for e in vfs::list(dir)? {
        let p = dir.join(&e.name);
        match e.kind {
            vfs::Kind::Dir => walk(root, &p, out)?,
            vfs::Kind::File => {
                let rel = p.strip_prefix(root).map_err(io::Error::other)?.to_path_buf();
                let m = e.meta.ok_or_else(|| io::Error::other(format!("{}: cannot read its size", p.display())))?;
                out.push((rel, p, m.len()));
            }
            vfs::Kind::Symlink | vfs::Kind::Other => {}
        }
    }
    Ok(())
}

/// A folder file's relative path as a name for [`zipname::decode_names`], and whether it is known to be Unicode. On
/// Unix, its bytes, whose encoding is detected like that of a ZIP's names without the UTF-8 flag (SPEC §10; on macOS
/// they are UTF-8). On Windows, where names are UTF-16, its UTF-8 (an unpaired surrogate becomes U+FFFD).
fn folder_name(p: &Path) -> (Vec<u8>, bool) {
    #[cfg(windows)]
    {
        (p.to_string_lossy().into_owned().into_bytes(), true)
    }
    #[cfg(not(windows))]
    {
        (szn_sys::path::to_bytes(p.as_os_str()), false)
    }
}
