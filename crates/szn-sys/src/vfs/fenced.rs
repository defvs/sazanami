//! The backend of fenced paths ([`super::fence`]) that no mounted folder holds: every call fails as if nothing were
//! there, naming the path.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use super::{Backend, Entry, Metadata};

/// Refuses everything.
pub(super) struct Fenced;

/// The error for a path no folder grant covers.
pub(super) fn refused(at: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{}: no folder access covers it (pick the folder again)", at.display()),
    )
}

impl Backend for Fenced {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        Err(refused(dir))
    }
    fn metadata(&self, at: &Path) -> io::Result<Metadata> {
        Err(refused(at))
    }
    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata> {
        Err(refused(at))
    }
    fn open(&self, at: &Path) -> io::Result<File> {
        Err(refused(at))
    }
    fn open_rw(&self, at: &Path) -> io::Result<File> {
        Err(refused(at))
    }
    fn create_new(&self, at: &Path) -> io::Result<File> {
        Err(refused(at))
    }
    fn create_dir(&self, at: &Path) -> io::Result<()> {
        Err(refused(at))
    }
    fn create_private_dir(&self, at: &Path) -> io::Result<()> {
        Err(refused(at))
    }
    fn create_dir_all(&self, at: &Path) -> io::Result<()> {
        Err(refused(at))
    }
    fn rename(&self, from: &Path, _to: &Path) -> io::Result<()> {
        Err(refused(from))
    }
    fn remove_file(&self, at: &Path) -> io::Result<()> {
        Err(refused(at))
    }
    fn remove_dir(&self, at: &Path) -> io::Result<()> {
        Err(refused(at))
    }
    fn remove_dir_all(&self, at: &Path) -> io::Result<()> {
        Err(refused(at))
    }
    fn copy_permissions(&self, _from: &Path, to: &Path) -> io::Result<()> {
        Err(refused(to))
    }
    fn free_space(&self, at: &Path) -> io::Result<u64> {
        Err(refused(at))
    }
    fn canonical(&self, at: &Path) -> io::Result<PathBuf> {
        Err(refused(at))
    }
    fn watchable(&self, _at: &Path) -> bool {
        false
    }
    fn local_path(&self, _at: &Path) -> Option<PathBuf> {
        None
    }
}
