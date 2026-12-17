//! [`Std`]: the user's folders as plain paths, `std::fs` (the desktop, the CLI, and on Android the data folder).

#![allow(clippy::disallowed_methods, reason = "the std::fs backend itself")]

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use super::{Backend, Entry, Kind, Metadata};

/// `std::fs`, as the desktop has always done.
#[derive(Clone, Copy, Debug, Default)]
pub struct Std;

impl Backend for Std {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir)? {
            let e = e?;
            let Ok(t) = e.file_type() else { continue };
            let kind = if t.is_symlink() {
                Kind::Symlink
            } else if t.is_dir() {
                Kind::Dir
            } else if t.is_file() {
                Kind::File
            } else {
                Kind::Other
            };
            // Windows answers a listed entry's metadata from the folder listing, which can be behind the file (a
            // hard link changed under its other name, a file being written): ask the file, as the walk always has.
            let meta = if t.is_symlink() || cfg!(windows) { fs::metadata(e.path()) } else { e.metadata() };
            out.push(Entry { name: e.file_name(), kind, meta: meta.ok().map(|m| Metadata::from(&m)) });
        }
        Ok(out)
    }

    fn metadata(&self, at: &Path) -> io::Result<Metadata> {
        fs::metadata(at).map(|m| Metadata::from(&m))
    }

    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata> {
        fs::symlink_metadata(at).map(|m| Metadata::from(&m))
    }

    fn open(&self, at: &Path) -> io::Result<File> {
        File::open(at)
    }

    fn open_rw(&self, at: &Path) -> io::Result<File> {
        fs::OpenOptions::new().read(true).write(true).open(at)
    }

    fn create_new(&self, at: &Path) -> io::Result<File> {
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
        }
        o.open(at)
    }

    fn create_dir(&self, at: &Path) -> io::Result<()> {
        fs::create_dir(at)
    }

    fn create_private_dir(&self, at: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(at)
        }
        #[cfg(windows)]
        {
            fs::create_dir(at)
        }
    }

    fn create_dir_all(&self, at: &Path) -> io::Result<()> {
        fs::create_dir_all(at)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn remove_file(&self, at: &Path) -> io::Result<()> {
        fs::remove_file(at)
    }

    fn remove_dir(&self, at: &Path) -> io::Result<()> {
        fs::remove_dir(at)
    }

    fn remove_dir_all(&self, at: &Path) -> io::Result<()> {
        fs::remove_dir_all(at)
    }

    fn copy_permissions(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::set_permissions(to, fs::metadata(from)?.permissions())
    }

    fn free_space(&self, at: &Path) -> io::Result<u64> {
        crate::disk::local_free_space(at)
    }

    fn canonical(&self, at: &Path) -> io::Result<PathBuf> {
        dunce::canonicalize(at)
    }

    fn watchable(&self, _at: &Path) -> bool {
        true
    }

    fn local_path(&self, at: &Path) -> Option<PathBuf> {
        Some(at.to_path_buf())
    }
}
