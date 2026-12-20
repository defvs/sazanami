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

    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        rename_new_from(Way::Native, from, to)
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

/// The ways [`Std`]'s `rename_new` tries, in this order: a way the system or the file system cannot do (an error
/// other than `AlreadyExists`, `NotFound` or `CrossesDevices`) passes to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// A rename that refuses an existing name: `renameat2(RENAME_NOREPLACE)` on Linux, `renameatx_np(RENAME_EXCL)`
    /// on macOS; none elsewhere (on Android the app sandbox may stop the app on a system call it does not allow).
    /// FAT, exFAT, FUSE and older kernels refuse it (`EINVAL`, `ENOSYS`).
    Native,
    /// A hard link at `to` (which refuses an existing name), then `from` removed. File systems without hard links
    /// (FAT, exFAT, some network and Android storage) refuse it.
    Link,
    /// A look at `to`, then a rename: a file made at `to` between the two is replaced.
    Look,
}

/// Whether `rename_new` passes an error to the next way: anything but a name taken, a path missing, or two file
/// systems (each way would answer the same).
fn next_way(e: &io::Error) -> bool {
    !matches!(e.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound | io::ErrorKind::CrossesDevices)
}

/// [`Std`]'s `rename_new`, from `way` on.
fn rename_new_from(way: Way, from: &Path, to: &Path) -> io::Result<()> {
    match way {
        Way::Native => match native_rename_new(from, to) {
            Err(e) if next_way(&e) => rename_new_from(Way::Link, from, to),
            r => r,
        },
        Way::Link => match fs::hard_link(from, to) {
            Ok(()) => fs::remove_file(from).inspect_err(|_| {
                let _ = fs::remove_file(to);
            }),
            Err(e) if next_way(&e) => rename_new_from(Way::Look, from, to),
            Err(e) => Err(e),
        },
        Way::Look => match fs::symlink_metadata(to) {
            Ok(_) => Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
            Err(e) => Err(e),
        },
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
fn native_rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
fn native_rename_new(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAYS: [Way; 3] = [Way::Native, Way::Link, Way::Look];

    #[test]
    fn rename_new_moves_to_a_new_name_each_way() {
        for way in WAYS {
            let t = tempfile::tempdir().unwrap();
            let (a, b) = (t.path().join("a"), t.path().join("b"));
            fs::write(&a, b"new").unwrap();
            rename_new_from(way, &a, &b).unwrap();
            assert!(!a.exists(), "{way:?}");
            assert_eq!(fs::read(&b).unwrap(), b"new", "{way:?}");
            // Nothing to move.
            assert_eq!(rename_new_from(way, &a, &t.path().join("c")).unwrap_err().kind(), io::ErrorKind::NotFound);
        }
        // A folder has no hard link: the link step passes to the next.
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        fs::create_dir(&a).unwrap();
        fs::write(a.join("x"), b"x").unwrap();
        rename_new_from(Way::Link, &a, &b).unwrap();
        assert_eq!(fs::read(b.join("x")).unwrap(), b"x");
        assert!(!a.exists());
    }

    #[test]
    fn rename_new_keeps_a_name_taken_each_way() {
        for way in WAYS {
            let t = tempfile::tempdir().unwrap();
            let (a, b) = (t.path().join("a"), t.path().join("b"));
            fs::write(&a, b"new").unwrap();
            fs::write(&b, b"old").unwrap();
            let e = rename_new_from(way, &a, &b).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{way:?}: {e}");
            assert_eq!(fs::read(&a).unwrap(), b"new", "{way:?}");
            assert_eq!(fs::read(&b).unwrap(), b"old", "{way:?}");
            // A link at `to`, also one that points nowhere, is a name taken.
            #[cfg(unix)]
            {
                let c = t.path().join("c");
                std::os::unix::fs::symlink(t.path().join("nothing"), &c).unwrap();
                let e = rename_new_from(way, &a, &c).unwrap_err();
                assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{way:?}: {e}");
                assert!(fs::symlink_metadata(&c).unwrap().is_symlink() && a.exists(), "{way:?}");
            }
        }
    }
}
