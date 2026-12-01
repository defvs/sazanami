//! Listing library folders and ZIP files: what is there, with sizes and modification times, without reading files.

use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use szn_rip::zipname::{self, RawName};

/// What part of a library folder a scan covers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Scope {
    /// The folder, relative to the library folder (empty for the library folder itself).
    pub dir: PathBuf,
    /// The folder and everything below it, or only the files directly in it.
    pub recursive: bool,
}

impl Scope {
    /// The whole library folder.
    pub fn all() -> Self {
        Self { dir: PathBuf::new(), recursive: true }
    }

    /// Whether a file at `rel` (relative to the library folder) is in the scope.
    pub fn covers(&self, rel: &Path) -> bool {
        if self.recursive { rel.starts_with(&self.dir) } else { rel.parent() == Some(self.dir.as_path()) }
    }

    /// Whether every file of `other` is in this scope.
    fn contains(&self, other: &Scope) -> bool {
        if self.recursive { other.dir.starts_with(&self.dir) } else { !other.recursive && other.dir == self.dir }
    }
}

/// Scopes without those another one contains.
pub(crate) fn merge(mut scopes: Vec<Scope>) -> Vec<Scope> {
    scopes.sort_by_key(|a| (a.dir.components().count(), !a.recursive));
    let mut out: Vec<Scope> = Vec::new();
    for s in scopes {
        if !out.iter().any(|o| o.contains(&s)) {
            out.push(s);
        }
    }
    out
}

/// A plain file found in a library folder.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    /// Relative to the library folder.
    pub rel: PathBuf,
    /// Size in bytes.
    pub size: u64,
    /// Modification time, Unix ms.
    pub mtime_ms: u64,
}

/// Modification time in Unix ms (0 when the file system has none).
pub(crate) fn mtime_ms(m: &fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// Whether a name is hidden (starts with `.`): such files and folders are left out (the rebuild writer works in
/// hidden `.szn-rebuild-*` folders).
pub(crate) fn hidden(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&b'.')
}

/// Whether any component of a relative path is hidden.
pub(crate) fn hidden_path(rel: &Path) -> bool {
    rel.components().any(|c| hidden(c.as_os_str()))
}

/// Whether a file name ends with `.zip` (any case): such files are read as folders.
pub(crate) fn is_zip(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// What a walk gives.
#[derive(Default)]
pub(crate) struct Walk {
    pub files: Vec<Found>,
    /// Folders (relative) that could not be listed: what the index has below them is kept.
    pub unreadable: Vec<PathBuf>,
    /// Messages, with the relative path.
    pub errors: Vec<(PathBuf, String)>,
    /// The scope's folder does not exist.
    pub missing: bool,
}

/// Lists the files of a scope: regular files and symbolic links to files, not following links to folders, leaving
/// out hidden names and the folders in `skip` (other library folders inside this one, absolute paths).
pub(crate) fn walk(root: &Path, scope: &Scope, skip: &[PathBuf], out: &mut Walk, seen: &dyn Fn(&Path)) {
    let start = root.join(&scope.dir);
    match fs::symlink_metadata(&start) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => out.missing = true,
        Err(e) => {
            out.unreadable.push(scope.dir.clone());
            out.errors.push((scope.dir.clone(), e.to_string()));
        }
        Ok(m) if m.is_dir() => walk_dir(&start, &scope.dir, scope.recursive, skip, out, seen),
        Ok(_) => {
            // A file where a folder was (a scope made from an event): the file itself.
            if let Some(f) = found(&start, &scope.dir) {
                seen(&f.rel);
                out.files.push(f);
            }
        }
    }
}

fn found(abs: &Path, rel: &Path) -> Option<Found> {
    let m = fs::metadata(abs).ok()?;
    m.is_file().then(|| Found { rel: rel.to_path_buf(), size: m.len(), mtime_ms: mtime_ms(&m) })
}

fn walk_dir(abs: &Path, rel: &Path, recursive: bool, skip: &[PathBuf], out: &mut Walk, seen: &dyn Fn(&Path)) {
    let rd = match fs::read_dir(abs) {
        Ok(rd) => rd,
        Err(e) => {
            out.unreadable.push(rel.to_path_buf());
            out.errors.push((rel.to_path_buf(), format!("cannot list the folder: {e}")));
            return;
        }
    };
    let mut dirs = Vec::new();
    for e in rd {
        let e = match e {
            Ok(e) => e,
            Err(err) => {
                out.unreadable.push(rel.to_path_buf());
                out.errors.push((rel.to_path_buf(), format!("cannot list the folder: {err}")));
                continue;
            }
        };
        let name = e.file_name();
        if hidden(&name) {
            continue;
        }
        let (a, r) = (e.path(), rel.join(&name));
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            if recursive && !skip.contains(&a) {
                dirs.push((a, r));
            }
        } else if (t.is_file() || t.is_symlink())
            && let Some(f) = found(&a, &r)
        {
            // A link to a folder is not followed; a link to a file is read as the file.
            seen(&f.rel);
            out.files.push(f);
        }
    }
    for (a, r) in dirs {
        walk_dir(&a, &r, recursive, skip, out, seen);
    }
}

/// One member of a ZIP file.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    /// The name exactly as stored.
    pub raw: Vec<u8>,
    /// The decoded path (`/` separators).
    pub name: String,
    /// The decoded folder of the member inside the ZIP (empty at the top).
    pub dir: String,
    /// The decoded file name.
    pub file_name: String,
    /// Uncompressed size.
    pub size: u64,
    /// The central directory CRC-32.
    pub crc32: u32,
}

/// A member left out of a listing: its name as shown, and why.
pub(crate) type LeftOut = (String, String);

/// The members of a ZIP file from its central directory (no member is read), and the members left out with the
/// reason: names refused by SPEC §10 (absolute, `..`), encrypted members, symbolic links, repeated names. Folders,
/// hidden names and `__MACOSX` are left out silently.
pub(crate) fn list_zip(path: &Path) -> io::Result<(Vec<Member>, Vec<LeftOut>)> {
    let mut za = zip::ZipArchive::new(BufReader::new(File::open(path)?)).map_err(io::Error::other)?;
    struct Raw {
        raw: Vec<u8>,
        utf8: bool,
        dir: bool,
        size: u64,
        crc32: u32,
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
            crc32: f.crc32(),
            skip,
        });
    }
    let names = zipname::decode_names(&raws.iter().map(|r| RawName { raw: &r.raw, utf8: r.utf8 }).collect::<Vec<_>>());
    let mut out = Vec::new();
    let mut left_out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (r, n) in raws.into_iter().zip(names.names) {
        let m = match n {
            Err(refused) => {
                left_out.push((refused.shown, refused.reason.to_string()));
                continue;
            }
            Ok(m) => m,
        };
        if r.dir || m.dir || m.components[0] == "__MACOSX" || m.components.iter().any(|c| c.starts_with('.')) {
            continue;
        }
        if let Some(why) = r.skip {
            left_out.push((m.path(), why.into()));
            continue;
        }
        if !seen.insert(r.raw.clone()) {
            left_out.push((m.path(), "a second member of the same name".into()));
            continue;
        }
        let (dir, file_name) = match m.components.split_last() {
            Some((last, dir)) => (dir.join("/"), last.clone()),
            None => continue,
        };
        out.push(Member { raw: r.raw, name: m.path(), dir, file_name, size: r.size, crc32: r.crc32 });
    }
    Ok((out, left_out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(dir: &str, recursive: bool) -> Scope {
        Scope { dir: dir.into(), recursive }
    }

    #[test]
    fn scopes() {
        assert!(s("", true).covers(Path::new("a/b.flac")));
        assert!(s("a", true).covers(Path::new("a/b/c.flac")));
        assert!(s("a", true).covers(Path::new("a")));
        assert!(!s("a", true).covers(Path::new("ab/c.flac")));
        assert!(s("a", false).covers(Path::new("a/b.flac")));
        assert!(!s("a", false).covers(Path::new("a/b/c.flac")));
        assert!(s("", false).covers(Path::new("x.zip")));
        assert!(!s("", false).covers(Path::new("a/x.zip")));
        let m = merge(vec![s("a/b", true), s("a", false), s("a", true), s("c", false), s("c", false), s("c/d", true)]);
        assert_eq!(m, [s("a", true), s("c", false), s("c/d", true)]);
        assert_eq!(merge(vec![s("x", true), s("", true)]), [s("", true)]);
    }

    #[test]
    fn hidden_names() {
        assert!(hidden_path(Path::new("a/.szn-rebuild-1/x.flac")));
        assert!(!hidden_path(Path::new("a/b.c/x.flac")));
        assert!(is_zip(Path::new("a/B.ZIP")) && !is_zip(Path::new("a/zip")));
    }
}
