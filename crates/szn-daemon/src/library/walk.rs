//! Listing library folders and ZIP files: what is there, with sizes and modification times, without reading files.

use std::collections::HashMap;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use szn_rip::zipname::{self, RawName};
use szn_sys::vfs::{self, Kind};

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
pub(crate) fn mtime_ms(m: &vfs::Metadata) -> u64 {
    m.mtime_ms()
}

/// Whether a name is hidden (starts with `.`): such files and folders are left out (the rebuild writer works in
/// hidden `.szn-<random>` folders).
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

/// The folders a walk listed (relative), each with its modification time (Unix ms) and whether it held another
/// folder: what a quick scan compares with.
pub(crate) type Dirs = HashMap<PathBuf, (u64, bool)>;

/// What a walk gives.
#[derive(Default)]
pub(crate) struct Walk {
    pub files: Vec<Found>,
    /// Folders (relative) that could not be listed: what the index has below them is kept.
    pub unreadable: Vec<PathBuf>,
    /// Folders (relative) a quick walk did not list again: unchanged, their index is kept.
    pub kept: Vec<PathBuf>,
    /// The folders listed, and those kept.
    pub dirs: Dirs,
    /// Messages, with the relative path.
    pub errors: Vec<(PathBuf, String)>,
    /// The scope's folder does not exist.
    pub missing: bool,
    /// Folders (relative) found with nothing in them, or gone with their folders above up to an empty one, each with
    /// the modification time (Unix ms) of that empty folder: maybe a mount point no longer mounted.
    pub empty: Vec<(PathBuf, u64)>,
    /// The walk was stopped ([`WalkOpts::stop`]): what it gives is not all there is.
    pub stopped: bool,
}

/// How a walk goes.
pub(crate) struct WalkOpts<'a> {
    /// Folders not to enter (other library folders inside this one, absolute paths).
    pub skip: &'a [PathBuf],
    /// A quick walk: the folders of the last walk. One that held no folder and whose modification time is the same
    /// is not listed again (where nothing tells of changes, on Android; SPEC §10, User folders).
    pub quick: Option<&'a Dirs>,
    /// Called with each file found (relative), for the progress.
    pub seen: &'a dyn Fn(&Path),
    /// Whether to stop (the scan was cancelled or stopped): looked at for each name listed.
    pub stop: &'a dyn Fn() -> bool,
}

/// Lists the files of a scope: regular files and symbolic links to files, not following links to folders, leaving
/// out hidden names and the folders in `opts.skip`.
pub(crate) fn walk(root: &Path, scope: &Scope, opts: &WalkOpts, out: &mut Walk) {
    if (opts.stop)() {
        out.stopped = true;
        return;
    }
    let start = root.join(&scope.dir);
    match vfs::symlink_metadata(&start) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            out.missing = true;
            // The nearest folder above that is there: when empty, the gone one may be below a mount point.
            let mut up = scope.dir.as_path();
            while let Some(p) = up.parent() {
                up = p;
                match vfs::symlink_metadata(&root.join(p)) {
                    Ok(m) if m.is_dir() => {
                        if vfs::list(&root.join(p)).is_ok_and(|l| l.iter().all(|e| hidden(&e.name))) {
                            out.empty.push((scope.dir.clone(), mtime_ms(&m)));
                        }
                        break;
                    }
                    Ok(_) => break,
                    Err(_) => {}
                }
            }
        }
        Err(e) => {
            out.unreadable.push(scope.dir.clone());
            out.errors.push((scope.dir.clone(), e.to_string()));
        }
        Ok(m) if m.is_dir() => walk_dir(&start, &scope.dir, mtime_ms(&m), scope.recursive, opts, out),
        Ok(_) => {
            // A file where a folder was (a scope made from an event): the file itself.
            if let Some(f) = found(&start, &scope.dir) {
                (opts.seen)(&f.rel);
                out.files.push(f);
            }
        }
    }
}

fn found(abs: &Path, rel: &Path) -> Option<Found> {
    let m = vfs::metadata(abs).ok()?;
    m.is_file().then(|| Found { rel: rel.to_path_buf(), size: m.len(), mtime_ms: mtime_ms(&m) })
}

fn walk_dir(abs: &Path, rel: &Path, mtime: u64, recursive: bool, opts: &WalkOpts, out: &mut Walk) {
    // One listing gives each name's kind, size and modification time (one query per folder on Android).
    let list = match vfs::list(abs) {
        Ok(list) => list,
        Err(e) => {
            out.unreadable.push(rel.to_path_buf());
            out.errors.push((rel.to_path_buf(), format!("cannot list the folder: {e}")));
            return;
        }
    };
    let mut dirs = Vec::new();
    let mut held_dirs = false;
    let mut held = false;
    for e in list {
        if (opts.stop)() {
            out.stopped = true;
            return;
        }
        if hidden(&e.name) {
            continue;
        }
        held = true;
        let (a, r) = (abs.join(&e.name), rel.join(&e.name));
        match e.kind {
            Kind::Dir => {
                if !opts.skip.contains(&a) {
                    held_dirs = true;
                    if recursive {
                        dirs.push((a, r, e.meta.as_ref().map_or(0, mtime_ms)));
                    }
                }
            }
            // A link to a folder is not followed; a link to a file is read as the file. When the listing gave no
            // details, they are asked again: a file whose details cannot be read keeps what the index has of it.
            Kind::File | Kind::Symlink => match e.meta.map_or_else(|| vfs::metadata(&a), Ok) {
                Ok(m) if m.is_file() => {
                    let f = Found { rel: r, size: m.len(), mtime_ms: mtime_ms(&m) };
                    (opts.seen)(&f.rel);
                    out.files.push(f);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    out.unreadable.push(r.clone());
                    out.errors.push((r, e.to_string()));
                }
            },
            Kind::Other => {}
        }
    }
    if !held {
        out.empty.push((rel.to_path_buf(), mtime));
    }
    out.dirs.insert(rel.to_path_buf(), (mtime, held_dirs));
    for (a, r, m) in dirs {
        // Unchanged since the last walk, and nothing below it but files: not listed again. A time of 0 is unknown.
        if m != 0 && opts.quick.and_then(|q| q.get(&r)) == Some(&(m, false)) {
            out.dirs.insert(r.clone(), (m, false));
            out.kept.push(r);
            continue;
        }
        walk_dir(&a, &r, m, recursive, opts, out);
        if out.stopped {
            return;
        }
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
    let mut za = zip::ZipArchive::new(BufReader::new(vfs::open(path)?)).map_err(io::Error::other)?;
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
