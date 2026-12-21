//! The user's folders (library folders, the download folder, group folders, import sources, rebuild outputs), behind
//! one interface (SPEC §10, "User folders"). Every file the node reads or writes there goes through these functions;
//! the data folder (keys, databases, caches, `tmp/`) is the node's own and uses `std::fs` directly.
//!
//! A path goes to the backend of the deepest folder [`mount`]ed above it, or to [`Std`] (`std::fs`, what the desktop
//! has) when none is. On Android each folder the user granted through the system's folder picker is mounted with the
//! Storage Access Framework backend; paths stay the real device paths (`/storage/emulated/0/Music/...`), so
//! the index, record paths and the API do not change.
//!
//! Every function mirrors the `std::fs` (or `Path`) one of the same name, with these differences under a mounted
//! folder: listings come with each entry's size and modification time ([`list`]); [`rename`] replaces a file at the
//! destination by a journaled swap instead of `rename(2)`; files have no Unix modes ([`copy_permissions`] does
//! nothing); [`local_path`] is `None` (other programs cannot open the path); nothing can be watched ([`watchable`]).
//! What comes back from an open is a plain [`File`], whatever the backend.

mod fenced;
#[cfg(unix)]
pub mod saf;
mod std_fs;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use std_fs::Std;

/// What a name is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A regular file.
    File,
    /// A folder.
    Dir,
    /// A symbolic link (never under a mounted folder: document providers have none).
    Symlink,
    /// Anything else (a device, a socket, a pipe).
    Other,
}

/// What [`metadata`] answers: the parts of `std::fs::Metadata` every backend has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    kind: Kind,
    len: u64,
    modified: Option<SystemTime>,
}

impl Metadata {
    /// Metadata of these parts. `modified` is `None` when the file system keeps no time.
    pub fn new(kind: Kind, len: u64, modified: Option<SystemTime>) -> Self {
        Self { kind, len, modified }
    }

    /// What the name is.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Whether it is a regular file.
    pub fn is_file(&self) -> bool {
        self.kind == Kind::File
    }

    /// Whether it is a folder.
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }

    /// Whether it is a symbolic link (only from [`symlink_metadata`] and [`Entry::kind`]).
    pub fn is_symlink(&self) -> bool {
        self.kind == Kind::Symlink
    }

    /// The size in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the size is 0.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The modification time, as `std::fs::Metadata::modified`: an error when the file system keeps none.
    pub fn modified(&self) -> io::Result<SystemTime> {
        self.modified.ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "no modification time"))
    }

    /// The modification time in Unix ms; 0 when there is none (or it is before 1970).
    pub fn mtime_ms(&self) -> u64 {
        self.modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
    }
}

impl From<&std::fs::Metadata> for Metadata {
    fn from(m: &std::fs::Metadata) -> Self {
        let t = m.file_type();
        let kind = if t.is_symlink() {
            Kind::Symlink
        } else if t.is_dir() {
            Kind::Dir
        } else if t.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        Self { kind, len: m.len(), modified: m.modified().ok() }
    }
}

/// A time from Unix ms (what document providers give).
pub fn time_from_ms(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

/// One name in a folder.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The name.
    pub name: OsString,
    /// What the name is, a link not followed.
    pub kind: Kind,
    /// What it is, its size and modification time, a link followed (to what it points to); `None` when that cannot
    /// be read (a dangling link, a name removed since the listing).
    pub meta: Option<Metadata>,
}

/// One backend: how the files below a mounted folder are reached. Paths given are absolute, below the folder the
/// backend is mounted at (for [`Std`], any path).
pub trait Backend: Send + Sync {
    /// The names in a folder, with their metadata.
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>>;
    /// Metadata, a link followed.
    fn metadata(&self, at: &Path) -> io::Result<Metadata>;
    /// Metadata, a link not followed.
    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata>;
    /// Opens a regular file to read, seekable.
    fn open(&self, at: &Path) -> io::Result<File>;
    /// Opens a regular file to read and write (seek and `set_len` too), without truncating it.
    fn open_rw(&self, at: &Path) -> io::Result<File>;
    /// Creates a new file to write (and seek); fails when the name exists, a link included (never followed).
    fn create_new(&self, at: &Path) -> io::Result<File>;
    /// Makes a folder; fails when the name exists.
    fn create_dir(&self, at: &Path) -> io::Result<()>;
    /// Makes a folder for staged files that only the user can open where the file system has modes (0700); fails
    /// when the name exists.
    fn create_private_dir(&self, at: &Path) -> io::Result<()>;
    /// Makes a folder and its missing parents.
    fn create_dir_all(&self, at: &Path) -> io::Result<()> {
        create_dir_all_with(self, at)
    }
    /// Moves a file or folder to `to`, replacing a file there.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Moves a file or folder to `to`, which must not exist: `AlreadyExists` when it does (a link included), both
    /// left as they were. By default a look at `to`, then [`Backend::rename`]: a file made at `to` between the two is
    /// replaced; backends whose move can refuse an existing name do it in the move.
    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self.symlink_metadata(to) {
            Ok(_) => Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.rename(from, to),
            Err(e) => Err(e),
        }
    }
    /// Removes a file.
    fn remove_file(&self, at: &Path) -> io::Result<()>;
    /// Removes an empty folder.
    fn remove_dir(&self, at: &Path) -> io::Result<()>;
    /// Removes a folder and everything in it.
    fn remove_dir_all(&self, at: &Path) -> io::Result<()>;
    /// Gives `to` the permissions of `from` (Unix modes, Windows read-only flag); nothing where files have none.
    fn copy_permissions(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Free bytes for the user on the volume holding `at`, which must exist.
    fn free_space(&self, at: &Path) -> io::Result<u64>;
    /// The path made absolute, its links resolved; an error when it does not exist.
    fn canonical(&self, at: &Path) -> io::Result<PathBuf>;
    /// Whether the system's change notifications work below `at`.
    fn watchable(&self, at: &Path) -> bool;
    /// A path to `at` other programs can open, if there is one.
    fn local_path(&self, at: &Path) -> Option<PathBuf>;
}

/// [`Backend::create_dir_all`] from `metadata` and `create_dir`, for backends without one of their own.
pub fn create_dir_all_with<B: Backend + ?Sized>(b: &B, at: &Path) -> io::Result<()> {
    match b.metadata(at) {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} is not a folder", at.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if let Some(parent) = at.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_dir_all_with(b, parent)?;
    }
    match b.create_dir(at) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && b.metadata(at).is_ok_and(|m| m.is_dir()) => Ok(()),
        r => r,
    }
}

struct Mount {
    root: PathBuf,
    backend: Arc<dyn Backend>,
}

static MOUNTS: RwLock<Vec<Mount>> = RwLock::new(Vec::new());
/// Folders whose paths no mount covers are refused (`NotFound`), not sent to [`Std`].
static FENCES: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());
/// Whether anything is mounted or fenced: the desktop never takes the locks.
static ANY: AtomicBool = AtomicBool::new(false);

/// Refuses the paths below `root` (absolute) that no mounted folder holds, instead of sending them to [`Std`]: on
/// Android, shared storage (`/storage`) is reached only through the folders the user granted, and a path below a
/// folder whose grant is gone must read as missing, not as what the app may see of it without a grant.
pub fn fence(root: PathBuf) {
    let mut f = FENCES.write().unwrap_or_else(|e| e.into_inner());
    if !f.contains(&root) {
        f.push(root);
    }
    ANY.store(true, Ordering::SeqCst);
}

/// Sends the paths below `root` (absolute) to `backend`, until [`unmount`]ed. A folder mounted again gets the new
/// backend. A mount inside another one takes the paths below it.
pub fn mount(root: PathBuf, backend: Arc<dyn Backend>) {
    let mut m = MOUNTS.write().unwrap_or_else(|e| e.into_inner());
    m.retain(|x| x.root != root);
    m.push(Mount { root, backend });
    ANY.store(true, Ordering::SeqCst);
}

/// Sends the paths below `root` back to the backend above it; whether it was mounted.
pub fn unmount(root: &Path) -> bool {
    let mut m = MOUNTS.write().unwrap_or_else(|e| e.into_inner());
    let before = m.len();
    m.retain(|x| x.root != root);
    let fenced = !FENCES.read().unwrap_or_else(|e| e.into_inner()).is_empty();
    ANY.store(!m.is_empty() || fenced, Ordering::SeqCst);
    m.len() != before
}

/// The folders mounted.
pub fn mounted() -> Vec<PathBuf> {
    MOUNTS.read().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.root.clone()).collect()
}

/// Whether `at` is below a mounted folder (not on [`Std`]).
pub fn is_mounted(at: &Path) -> bool {
    matches!(via(at), Via::Mounted(_))
}

/// Whether `at` is below a fence and no mounted folder holds it: a folder whose access is gone.
pub fn is_fenced(at: &Path) -> bool {
    matches!(via(at), Via::Fenced)
}

/// The backend for `at`.
enum Via {
    Std,
    Mounted(Arc<dyn Backend>),
    Fenced,
}

impl std::ops::Deref for Via {
    type Target = dyn Backend;
    fn deref(&self) -> &Self::Target {
        match self {
            Via::Std => &Std,
            Via::Mounted(b) => b.as_ref(),
            Via::Fenced => &fenced::Fenced,
        }
    }
}

/// The deepest mount holding `at`, with its root; `..` resolved first, so that a path cannot leave its mount by
/// name.
fn mount_of(at: &Path) -> Option<(PathBuf, Arc<dyn Backend>)> {
    if !ANY.load(Ordering::SeqCst) {
        return None;
    }
    let at = absolute_lexical(at);
    let m = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    m.iter()
        .filter(|x| at.starts_with(&x.root))
        .max_by_key(|x| x.root.components().count())
        .map(|x| (x.root.clone(), x.backend.clone()))
}

/// Whether `at`, which no mount holds, is below a fence.
fn fenced(at: &Path) -> bool {
    ANY.load(Ordering::SeqCst) && {
        let at = absolute_lexical(at);
        FENCES.read().unwrap_or_else(|e| e.into_inner()).iter().any(|f| at.starts_with(f))
    }
}

/// The backend for `at`: the deepest mount holding it, else a fence holding it, else [`Std`].
fn via(at: &Path) -> Via {
    match mount_of(at) {
        Some((_, b)) => Via::Mounted(b),
        None if fenced(at) => Via::Fenced,
        None => Via::Std,
    }
}

/// The names in a folder, with their kinds and (links followed) metadata. On [`Std`] a name whose kind cannot be
/// read is left out.
pub fn list(dir: &Path) -> io::Result<Vec<Entry>> {
    via(dir).list(dir)
}

/// `std::fs::metadata`: a link followed.
pub fn metadata(at: &Path) -> io::Result<Metadata> {
    via(at).metadata(at)
}

/// `std::fs::symlink_metadata`: a link not followed.
pub fn symlink_metadata(at: &Path) -> io::Result<Metadata> {
    via(at).symlink_metadata(at)
}

/// `Path::exists`: whether [`metadata`] succeeds.
pub fn exists(at: &Path) -> bool {
    metadata(at).is_ok()
}

/// `Path::is_dir`: a folder, a link followed.
pub fn is_dir(at: &Path) -> bool {
    metadata(at).is_ok_and(|m| m.is_dir())
}

/// `Path::is_file`: a regular file, a link followed.
pub fn is_file(at: &Path) -> bool {
    metadata(at).is_ok_and(|m| m.is_file())
}

/// `File::open`: a regular file to read, seekable.
pub fn open(at: &Path) -> io::Result<File> {
    via(at).open(at)
}

/// `std::fs::read`.
pub fn read(at: &Path) -> io::Result<Vec<u8>> {
    let mut f = open(at)?;
    let mut out = Vec::with_capacity(f.metadata().map_or(0, |m| m.len() as usize));
    f.read_to_end(&mut out)?;
    Ok(out)
}

/// `std::fs::read_to_string`.
pub fn read_to_string(at: &Path) -> io::Result<String> {
    String::from_utf8(read(at)?).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8 text"))
}

/// Opens a regular file to read and write, seek and `set_len`, without truncating it.
pub fn open_rw(at: &Path) -> io::Result<File> {
    via(at).open_rw(at)
}

/// Creates a new file to write and seek; fails when the name exists, a link included (never followed: Unix
/// `O_EXCL` and `O_NOFOLLOW`, Windows `CREATE_NEW`; under a mounted folder the name the provider gave is checked).
pub fn create_new(at: &Path) -> io::Result<File> {
    via(at).create_new(at)
}

/// `std::fs::create_dir`.
pub fn create_dir(at: &Path) -> io::Result<()> {
    via(at).create_dir(at)
}

/// Makes a folder for staged files, only the user can open where files have modes (Unix 0700); fails when the
/// name exists.
pub fn create_private_dir(at: &Path) -> io::Result<()> {
    via(at).create_private_dir(at)
}

/// `std::fs::create_dir_all`.
pub fn create_dir_all(at: &Path) -> io::Result<()> {
    via(at).create_dir_all(at)
}

/// Moves `from` to `to`, replacing a file at `to`. Both must be on one backend (else `CrossesDevices`, as
/// `rename(2)` across file systems). [`Std`]: `std::fs::rename`, atomic. A mounted folder: a move when `to` does
/// not exist, a journaled swap when it does (SPEC §10).
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    via_both(from, to)?.rename(from, to)
}

/// Moves `from` to `to`, which must not exist: `AlreadyExists` when it does (a link included), both left as they
/// were. Both must be on one backend (else `CrossesDevices`). [`Std`]: a rename that refuses an existing name where
/// the system has one (Linux, macOS), else a hard link then `from` removed, else (a file system without hard links)
/// a look then a rename. A mounted folder: a checked move (the provider never replaces a file).
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    via_both(from, to)?.rename_new(from, to)
}

/// The one backend `from` and `to` are both on.
fn via_both(from: &Path, to: &Path) -> io::Result<Via> {
    match (mount_of(from), mount_of(to)) {
        (None, _) if fenced(from) => Err(fenced::refused(from)),
        (_, None) if fenced(to) => Err(fenced::refused(to)),
        (None, None) => Ok(Via::Std),
        (Some((ra, ba)), Some((rb, _))) if ra == rb => Ok(Via::Mounted(ba)),
        _ => Err(io::Error::new(
            io::ErrorKind::CrossesDevices,
            format!("{} and {} are not in the same folder grant", from.display(), to.display()),
        )),
    }
}

/// `std::fs::remove_file`.
pub fn remove_file(at: &Path) -> io::Result<()> {
    via(at).remove_file(at)
}

/// `std::fs::remove_dir`: an empty folder.
pub fn remove_dir(at: &Path) -> io::Result<()> {
    via(at).remove_dir(at)
}

/// `std::fs::remove_dir_all`.
pub fn remove_dir_all(at: &Path) -> io::Result<()> {
    via(at).remove_dir_all(at)
}

/// Gives `to` the permissions `from` has (`std::fs::set_permissions` with those of `std::fs::metadata(from)`);
/// nothing under a mounted folder, where files have none.
pub fn copy_permissions(from: &Path, to: &Path) -> io::Result<()> {
    via(to).copy_permissions(from, to)
}

/// Free bytes for the user on the volume holding `at`, which must exist.
pub fn free_space(at: &Path) -> io::Result<u64> {
    via(at).free_space(at)
}

/// The path made absolute, links resolved (on Windows without the `\\?\` prefix when it is not needed); an error
/// when it does not exist. Under a mounted folder, the path with `.` and `..` resolved by name.
pub fn canonical(at: &Path) -> io::Result<PathBuf> {
    via(at).canonical(at)
}

/// Whether the system's change notifications work below `at` (they do not under a mounted folder: such folders
/// are rescanned instead).
pub fn watchable(at: &Path) -> bool {
    via(at).watchable(at)
}

/// A path to `at` another program (ffmpeg) can open, if there is one: the path itself on [`Std`], none under a
/// mounted folder.
pub fn local_path(at: &Path) -> Option<PathBuf> {
    via(at).local_path(at)
}

/// `at` made absolute (against the current folder) with `.` and `..` resolved by name, links not looked at.
pub fn absolute_lexical(at: &Path) -> PathBuf {
    use std::path::Component;
    let base = if at.is_absolute() { PathBuf::new() } else { std::env::current_dir().unwrap_or_default() };
    let mut out = base;
    for c in at.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests;
