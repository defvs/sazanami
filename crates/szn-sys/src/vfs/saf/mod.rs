//! The Storage Access Framework backend (SPEC §10, "User folders"): a folder the user granted with the system's
//! folder picker, reached through its document provider, the device's own storage provider
//! (`com.android.externalstorage.documents`).
//!
//! That provider names a document `<root id>:<path below the volume>` (`primary:Music/a.flac`), so a path below the
//! granted folder gives its document ID with no lookup: every call is one provider call, never a walk from the top
//! by name. What the provider cannot do is made up here:
//! - it never fails on a taken name, it picks `name (1)`: every document made or renamed is checked to have the ID
//!   asked for, and what came out otherwise is undone;
//! - it has no rename over a file: [`Backend::rename`] onto a file is a swap, journaled in the data folder and
//!   finished or undone when the folder is mounted again after the app was killed in the middle;
//! - it does not say how much space is free: `statvfs` of the path, else of a probe file made for it;
//! - it has no modes and no links.
//!
//! [`Provider`] is what the provider answers; on Android the app's helper class answers it through JNI.

#[cfg(target_os = "android")]
pub mod android;
#[cfg(any(test, feature = "fake-provider"))]
pub mod fake;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use super::{Backend, Entry, Kind, Metadata, absolute_lexical, time_from_ms};

/// A document as its provider describes it (one row of a child query).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    /// Its document ID.
    pub id: String,
    /// Its name (the display name).
    pub name: String,
    /// Whether it is a folder.
    pub dir: bool,
    /// Its size in bytes (0 for a folder).
    pub len: u64,
    /// Its modification time in Unix ms, when the provider gives one.
    pub mtime_ms: Option<u64>,
}

impl Doc {
    fn meta(&self) -> Metadata {
        let kind = if self.dir { Kind::Dir } else { Kind::File };
        Metadata::new(kind, self.len, self.mtime_ms.map(time_from_ms))
    }
}

/// How a document is opened (`ContentResolver.openFileDescriptor` modes; never the bare `w`, which stopped
/// truncating in Android 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `r`.
    Read,
    /// `rw`: read and write, not truncated.
    ReadWrite,
    /// `rwt`: read and write, truncated.
    Truncate,
}

impl Mode {
    /// The mode string.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Read => "r",
            Mode::ReadWrite => "rw",
            Mode::Truncate => "rwt",
        }
    }
}

/// The calls one granted folder's document provider answers (Android: `DocumentsContract` and `ContentResolver`
/// on document URIs built from the tree URI and these IDs). Errors keep the provider's message; a document that
/// does not exist is `NotFound`.
pub trait Provider: Send + Sync {
    /// The documents in a folder: one child query.
    fn children(&self, dir: &str) -> io::Result<Vec<Doc>>;
    /// One document.
    fn stat(&self, id: &str) -> io::Result<Doc>;
    /// An open file of the document (a detached descriptor).
    fn open(&self, id: &str, mode: Mode) -> io::Result<File>;
    /// Makes a document (a folder when `dir`, else an `application/octet-stream` file, so that no extension is
    /// added) in the folder `parent`; returns its ID, which may name another name than the one asked for.
    fn create(&self, parent: &str, dir: bool, name: &str) -> io::Result<String>;
    /// Renames a document in its folder; returns its new ID, which may name another name than the one asked for.
    fn rename(&self, id: &str, name: &str) -> io::Result<String>;
    /// Moves a document from the folder `from` to the folder `to`, keeping its name; fails when the name is taken
    /// there. Returns its new ID.
    fn move_to(&self, id: &str, from: &str, to: &str) -> io::Result<String>;
    /// Deletes a document, a folder with what it holds.
    fn delete(&self, id: &str) -> io::Result<()>;
}

impl<P: Provider + ?Sized> Provider for std::sync::Arc<P> {
    fn children(&self, dir: &str) -> io::Result<Vec<Doc>> {
        (**self).children(dir)
    }
    fn stat(&self, id: &str) -> io::Result<Doc> {
        (**self).stat(id)
    }
    fn open(&self, id: &str, mode: Mode) -> io::Result<File> {
        (**self).open(id, mode)
    }
    fn create(&self, parent: &str, dir: bool, name: &str) -> io::Result<String> {
        (**self).create(parent, dir, name)
    }
    fn rename(&self, id: &str, name: &str) -> io::Result<String> {
        (**self).rename(id, name)
    }
    fn move_to(&self, id: &str, from: &str, to: &str) -> io::Result<String> {
        (**self).move_to(id, from, to)
    }
    fn delete(&self, id: &str) -> io::Result<()> {
        (**self).delete(id)
    }
}

/// The ID of `name` in the folder `parent` (`primary:Music` + `a` = `primary:Music/a`; a volume's top,
/// `1A2B-3C4D:`, + `a` = `1A2B-3C4D:a`).
pub fn child_id(parent: &str, name: &str) -> String {
    if parent.ends_with(':') || parent.ends_with('/') { format!("{parent}{name}") } else { format!("{parent}/{name}") }
}

fn error(kind: io::ErrorKind, msg: String) -> io::Error {
    io::Error::new(kind, msg)
}

/// A swap in progress (SPEC §10, Rebuilding the release): the file `name` in `folder` is being replaced by `new`,
/// the old one renamed to `aside` first.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Swap {
    folder: PathBuf,
    name: String,
    aside: String,
    new: String,
}

impl Swap {
    fn encode(&self) -> String {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('\n', "\\n");
        let folder = self.folder.to_str().unwrap_or_default();
        format!("szn-swap 1\n{}\n{}\n{}\n{}\n", esc(folder), esc(&self.name), esc(&self.aside), esc(&self.new))
    }

    fn decode(text: &str) -> Option<Swap> {
        let unesc = |s: &str| {
            let mut out = String::new();
            let mut it = s.chars();
            while let Some(c) = it.next() {
                match (c, c == '\\') {
                    (_, true) => match it.next()? {
                        'n' => out.push('\n'),
                        x => out.push(x),
                    },
                    (c, false) => out.push(c),
                }
            }
            Some(out)
        };
        let mut l = text.split('\n');
        if l.next()? != "szn-swap 1" {
            return None;
        }
        let folder = PathBuf::from(unesc(l.next()?)?);
        let (name, aside, new) = (unesc(l.next()?)?, unesc(l.next()?)?, unesc(l.next()?)?);
        Some(Swap { folder, name, aside, new })
    }
}

/// One granted folder through its provider.
pub struct Saf<P: Provider> {
    provider: P,
    /// The folder's path on the device.
    root: PathBuf,
    /// The folder's document ID.
    top: String,
    /// Where swap journals go (in the data folder).
    journals: PathBuf,
    /// What could not be finished from the journals when mounted.
    recovery: Mutex<Vec<String>>,
}

impl<P: Provider> Saf<P> {
    /// The granted folder whose document ID is `top`, at `root` on the device; swaps are journaled in `journals`
    /// (a folder of the data folder, made if missing). Fails when the folder cannot be reached (an SD card taken out,
    /// a grant lost). Swaps a killed app left in the middle below `root` are finished or undone first.
    pub fn new(provider: P, root: PathBuf, top: String, journals: PathBuf) -> io::Result<Self> {
        let s = Saf { provider, root, top, journals, recovery: Mutex::new(Vec::new()) };
        let d = s.provider.stat(&s.top)?;
        if !d.dir {
            return Err(error(io::ErrorKind::NotADirectory, format!("{} is not a folder", s.root.display())));
        }
        s.recover();
        Ok(s)
    }

    /// The folder's path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder's document ID.
    pub fn top(&self) -> &str {
        &self.top
    }

    /// The provider.
    pub fn provider(&self) -> &P {
        &self.provider
    }

    /// What could not be finished from the journals when the folder was mounted (each kept for the next time).
    pub fn recovery_errors(&self) -> Vec<String> {
        self.recovery.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The document ID of `at`.
    pub fn id(&self, at: &Path) -> io::Result<String> {
        let p = absolute_lexical(at);
        let rel = p.strip_prefix(&self.root).map_err(|_| {
            error(
                io::ErrorKind::PermissionDenied,
                format!("{} is not in the granted folder {}", at.display(), self.root.display()),
            )
        })?;
        let mut id = self.top.clone();
        for c in rel.components() {
            let Component::Normal(name) = c else { continue };
            let name = name.to_str().ok_or_else(|| {
                error(
                    io::ErrorKind::InvalidInput,
                    format!("{}: a name that is not UTF-8 cannot be reached", at.display()),
                )
            })?;
            id = child_id(&id, name);
        }
        Ok(id)
    }

    /// The folder holding `at`, its ID, and the name of `at` in it.
    fn split(&self, at: &Path) -> io::Result<(PathBuf, String, String)> {
        let p = absolute_lexical(at);
        if p == self.root {
            return Err(error(
                io::ErrorKind::PermissionDenied,
                format!("{} is the granted folder itself", self.root.display()),
            ));
        }
        let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else {
            return Err(error(io::ErrorKind::InvalidInput, format!("{}: no name", at.display())));
        };
        let name =
            name.to_str().ok_or_else(|| error(io::ErrorKind::InvalidInput, format!("{}: not UTF-8", at.display())))?;
        Ok((parent.to_path_buf(), self.id(parent)?, name.to_owned()))
    }

    /// Makes `name` in the folder `parent` and checks the provider gave it that name; what it made otherwise is
    /// deleted and the name is taken (`AlreadyExists`).
    fn create_exact(&self, parent: &str, dir: bool, name: &str, at: &Path) -> io::Result<String> {
        let want = child_id(parent, name);
        let got = self.provider.create(parent, dir, name)?;
        if got != want {
            let _ = self.provider.delete(&got);
            return Err(error(io::ErrorKind::AlreadyExists, format!("{} exists", at.display())));
        }
        Ok(got)
    }

    /// Renames `id` (in the folder `parent`) to `name`, checked; another name given is renamed back to `back`.
    fn rename_exact(&self, id: &str, parent: &str, name: &str, back: &str) -> io::Result<String> {
        let want = child_id(parent, name);
        let got = self.provider.rename(id, name)?;
        if got != want {
            let _ = self.provider.rename(&got, back);
            return Err(error(io::ErrorKind::AlreadyExists, format!("the name {name} is taken")));
        }
        Ok(got)
    }

    /// Moves `from` (a new name) to `to`, which does not exist.
    fn move_new(&self, from: &Path, to: &Path, f: (&Path, &str, &str), t: (&Path, &str, &str)) -> io::Result<()> {
        let (fdir, fdir_id, fname) = f;
        let (tdir, tdir_id, tname) = t;
        let fid = child_id(fdir_id, fname);
        let tid = child_id(tdir_id, tname);
        if fdir == tdir {
            self.rename_exact(&fid, fdir_id, tname, fname).map_err(|e| taken(e, to))?;
            return Ok(());
        }
        // Another folder: the final name first, where it is, then the move (which keeps the name).
        let mut cur = fid.clone();
        if fname != tname {
            cur = self.rename_exact(&fid, fdir_id, tname, fname).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    error(e.kind(), format!("cannot move {}: {tname} is taken beside it", from.display()))
                } else {
                    e
                }
            })?;
        }
        match self.provider.move_to(&cur, fdir_id, tdir_id) {
            Ok(got) if got == tid => Ok(()),
            Ok(got) => Err(io::Error::other(format!("moved {} to {got}, not {tid}", from.display()))),
            Err(e) => {
                if cur != fid {
                    let _ = self.provider.rename(&cur, fname);
                }
                Err(taken(e, to))
            }
        }
    }

    /// Replaces the file `to` with `from` (SPEC §10): the journal written, `from` beside `to` under a hidden name,
    /// `to` renamed aside, `from` renamed to `to`'s name, the old file deleted, the journal removed.
    fn swap(&self, from: &Path, f: (&Path, &str, &str), t: (&Path, &str, &str)) -> io::Result<()> {
        let (fdir, fdir_id, fname) = f;
        let (tdir, tdir_id, tname) = t;
        let hex = crate::staging::random_name("", "")?;
        let hex = &hex[..16];
        let moved = fdir != tdir;
        let new = if moved { format!(".szn-new-{hex}") } else { fname.to_owned() };
        // The journal is written first: a swap cut short at any step below is finished or undone from it.
        let swap = Swap { folder: tdir.to_path_buf(), name: tname.to_owned(), aside: format!(".szn-old-{hex}"), new };
        let journal = self.write_journal(&swap, hex)?;
        let mut new_id = child_id(fdir_id, fname);
        if moved {
            let staged = self.rename_exact(&new_id, fdir_id, &swap.new, fname).and_then(|cur| {
                match self.provider.move_to(&cur, fdir_id, tdir_id) {
                    Ok(got) if got == child_id(tdir_id, &swap.new) => Ok(got),
                    Ok(got) => Err(io::Error::other(format!("moved {} to {got}", from.display()))),
                    Err(e) => {
                        let _ = self.provider.rename(&cur, fname);
                        Err(e)
                    }
                }
            });
            match staged {
                Ok(id) => new_id = id,
                Err(e) => {
                    remove_journal(&journal);
                    return Err(e);
                }
            }
        }
        // A failure from here: the new file, when it was moved in, goes back (see `unstage`); the journal stays only
        // when something is left for the next mount to finish.
        let new_gone = |new_id: &str| !moved || self.unstage(new_id, (fdir_id, fname), tdir_id, &swap.new);
        let tid = child_id(tdir_id, tname);
        let aside_id = match self.rename_exact(&tid, tdir_id, &swap.aside, tname) {
            Ok(id) => id,
            Err(e) => {
                if new_gone(&new_id) {
                    remove_journal(&journal);
                }
                return Err(e);
            }
        };
        if let Err(e) = self.rename_exact(&new_id, tdir_id, tname, &swap.new) {
            // Someone else's file took the name between the two renames: the old one goes back where it was.
            let back = self.provider.rename(&aside_id, tname);
            if back.is_ok_and(|id| id == tid) && new_gone(&new_id) {
                remove_journal(&journal);
            }
            return Err(e);
        }
        let _ = self.provider.delete(&aside_id);
        remove_journal(&journal);
        Ok(())
    }

    /// A swap from another folder that failed with the new file moved in beside the file to replace (as `new`, in
    /// the folder `tdir_id`): the new file goes back to its folder under its own name, as a failed rename leaves it,
    /// else it is deleted. Whether it is gone from the folder.
    fn unstage(&self, new_id: &str, from: (&str, &str), tdir_id: &str, new: &str) -> bool {
        let (fdir_id, fname) = from;
        match self.provider.move_to(new_id, tdir_id, fdir_id) {
            Ok(id) => {
                // Back in its folder; under the hidden name if it cannot have its own (from a rebuild, that folder
                // is its staging folder, removed with what it holds).
                let _ = self.rename_exact(&id, fdir_id, fname, new);
                true
            }
            Err(_) => self.provider.delete(new_id).is_ok(),
        }
    }

    /// Finishes or undoes the swaps the journals hold for folders below this one.
    fn recover(&self) {
        let Ok(list) = journal_files(&self.journals) else { return };
        for path in list {
            let Some(swap) = read_journal(&path) else { continue };
            if !swap.folder.starts_with(&self.root) {
                continue;
            }
            match self.finish(&swap) {
                Ok(()) => remove_journal(&path),
                Err(e) => self.recovery.lock().unwrap_or_else(|e| e.into_inner()).push(format!(
                    "replacing {} was cut short and cannot be finished: {e}",
                    swap.folder.join(&swap.name).display()
                )),
            }
        }
    }

    /// One swap from its journal: finished when the new file is still there, else undone if the old one is aside.
    fn finish(&self, swap: &Swap) -> io::Result<()> {
        let dir = self.id(&swap.folder)?;
        let (name, aside, new) = (child_id(&dir, &swap.name), child_id(&dir, &swap.aside), child_id(&dir, &swap.new));
        let there = |id: &str| match self.provider.stat(id) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        };
        let (has_name, has_aside, has_new) = (there(&name)?, there(&aside)?, there(&new)?);
        if has_new {
            if has_name {
                if has_aside {
                    return Err(error(io::ErrorKind::AlreadyExists, format!("{} and {} exist", swap.name, swap.aside)));
                }
                self.rename_exact(&name, &dir, &swap.aside, &swap.name)?;
            }
            self.rename_exact(&new, &dir, &swap.name, &swap.new)?;
            self.provider.delete(&aside)?;
        } else if has_name {
            if has_aside {
                self.provider.delete(&aside)?;
            }
        } else if has_aside {
            self.rename_exact(&aside, &dir, &swap.name, &swap.aside)?;
        }
        Ok(())
    }

    fn write_journal(&self, swap: &Swap, hex: &str) -> io::Result<PathBuf> {
        write_journal(&self.journals, swap, hex)
    }

    /// A free-space probe: a file made in the folder `dir`, its volume asked through the descriptor, then deleted.
    fn probe_free(&self, dir: &Path) -> io::Result<u64> {
        let probe = dir.join(crate::staging::random_name(".szn-free-", "")?);
        let f = self.create_new(&probe)?;
        let st = rustix::fs::fstatvfs(&f);
        drop(f);
        let _ = self.remove_file(&probe);
        let st = st?;
        Ok(st.f_bavail.saturating_mul(st.f_frsize))
    }
}

/// A taken name reported for the destination, as `rename(2)` would not; other errors as they are.
fn taken(e: io::Error, to: &Path) -> io::Error {
    if e.kind() == io::ErrorKind::AlreadyExists { error(e.kind(), format!("{} exists", to.display())) } else { e }
}

#[allow(clippy::disallowed_methods, reason = "journals are in the data folder")]
fn write_journal(dir: &Path, swap: &Swap, hex: &str) -> io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{hex}.swap"));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    f.write_all(swap.encode().as_bytes())?;
    f.sync_all()?;
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(path)
}

#[allow(clippy::disallowed_methods, reason = "journals are in the data folder")]
fn remove_journal(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[allow(clippy::disallowed_methods, reason = "journals are in the data folder")]
fn read_journal(path: &Path) -> Option<Swap> {
    Swap::decode(&std::fs::read_to_string(path).ok()?)
}

#[allow(clippy::disallowed_methods, reason = "journals are in the data folder")]
fn journal_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "swap"))
        .collect();
    out.sort();
    Ok(out)
}

impl<P: Provider> Backend for Saf<P> {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        let docs = self.provider.children(&self.id(dir)?)?;
        Ok(docs
            .into_iter()
            .map(|d| {
                let meta = d.meta();
                Entry { name: d.name.into(), kind: meta.kind(), meta: Some(meta) }
            })
            .collect())
    }

    fn metadata(&self, at: &Path) -> io::Result<Metadata> {
        self.provider.stat(&self.id(at)?).map(|d| d.meta())
    }

    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata> {
        self.metadata(at)
    }

    fn open(&self, at: &Path) -> io::Result<File> {
        let f = self.provider.open(&self.id(at)?, Mode::Read)?;
        // Range reads and ZIPs seek: a provider that hands out a pipe is not usable.
        if !f.metadata()?.is_file() {
            return Err(error(
                io::ErrorKind::Unsupported,
                format!("{}: the provider gave no regular file", at.display()),
            ));
        }
        Ok(f)
    }

    fn open_rw(&self, at: &Path) -> io::Result<File> {
        let f = self.provider.open(&self.id(at)?, Mode::ReadWrite)?;
        if !f.metadata()?.is_file() {
            return Err(error(
                io::ErrorKind::Unsupported,
                format!("{}: the provider gave no regular file", at.display()),
            ));
        }
        Ok(f)
    }

    fn create_new(&self, at: &Path) -> io::Result<File> {
        let (_, dir, name) = self.split(at)?;
        let id = self.create_exact(&dir, false, &name, at)?;
        self.provider.open(&id, Mode::ReadWrite)
    }

    fn create_dir(&self, at: &Path) -> io::Result<()> {
        let (_, dir, name) = self.split(at)?;
        self.create_exact(&dir, true, &name, at).map(drop)
    }

    /// A folder for staged files: no modes here, but a `.nomedia` file, so that the system's media index skips the
    /// partial files in it.
    fn create_private_dir(&self, at: &Path) -> io::Result<()> {
        let (_, dir, name) = self.split(at)?;
        let id = self.create_exact(&dir, true, &name, at)?;
        self.create_exact(&id, false, ".nomedia", &at.join(".nomedia")).map(drop)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (fdir, fdir_id, fname) = self.split(from)?;
        let (tdir, tdir_id, tname) = self.split(to)?;
        let (fid, tid) = (child_id(&fdir_id, &fname), child_id(&tdir_id, &tname));
        if fid == tid {
            return Ok(());
        }
        let src = self.provider.stat(&fid)?;
        let f = (fdir.as_path(), fdir_id.as_str(), fname.as_str());
        let t = (tdir.as_path(), tdir_id.as_str(), tname.as_str());
        // Shared storage ignores case: `a` to `A` in one folder is the same file under another name, through a
        // name of its own.
        if fdir == tdir && fname.to_lowercase() == tname.to_lowercase() {
            let hidden = format!(".szn-case-{}", &crate::staging::random_name("", "")?[..16]);
            let cur = self.rename_exact(&fid, &fdir_id, &hidden, &fname)?;
            return self.rename_exact(&cur, &fdir_id, &tname, &fname).map(drop);
        }
        match self.provider.stat(&tid) {
            Ok(dst) if dst.dir => {
                Err(error(io::ErrorKind::IsADirectory, format!("cannot replace the folder {}", to.display())))
            }
            Ok(_) if src.dir => Err(error(
                io::ErrorKind::NotADirectory,
                format!("cannot replace the file {} by a folder", to.display()),
            )),
            Ok(_) => self.swap(from, f, t),
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.move_new(from, to, f, t),
            Err(e) => Err(e),
        }
    }

    /// Never replaces: a name taken is refused before the move, and the move is checked (the provider gives a name
    /// taken since another one, which is undone, see [`Saf::move_new`]).
    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (fdir, fdir_id, fname) = self.split(from)?;
        let (tdir, tdir_id, tname) = self.split(to)?;
        self.provider.stat(&child_id(&fdir_id, &fname))?;
        match self.provider.stat(&child_id(&tdir_id, &tname)) {
            Ok(_) => Err(error(io::ErrorKind::AlreadyExists, format!("{} exists", to.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let f = (fdir.as_path(), fdir_id.as_str(), fname.as_str());
                let t = (tdir.as_path(), tdir_id.as_str(), tname.as_str());
                self.move_new(from, to, f, t)
            }
            Err(e) => Err(e),
        }
    }

    fn remove_file(&self, at: &Path) -> io::Result<()> {
        let id = self.id(at)?;
        if self.provider.stat(&id)?.dir {
            return Err(error(io::ErrorKind::IsADirectory, format!("{} is a folder", at.display())));
        }
        self.provider.delete(&id)
    }

    fn remove_dir(&self, at: &Path) -> io::Result<()> {
        let id = self.id(at)?;
        if !self.provider.stat(&id)?.dir {
            return Err(error(io::ErrorKind::NotADirectory, format!("{} is not a folder", at.display())));
        }
        if !self.provider.children(&id)?.is_empty() {
            return Err(error(io::ErrorKind::DirectoryNotEmpty, format!("{} is not empty", at.display())));
        }
        self.provider.delete(&id)
    }

    fn remove_dir_all(&self, at: &Path) -> io::Result<()> {
        let id = self.id(at)?;
        if !self.provider.stat(&id)?.dir {
            return Err(error(io::ErrorKind::NotADirectory, format!("{} is not a folder", at.display())));
        }
        self.provider.delete(&id)
    }

    fn copy_permissions(&self, _from: &Path, _to: &Path) -> io::Result<()> {
        Ok(())
    }

    fn free_space(&self, at: &Path) -> io::Result<u64> {
        let m = self.metadata(at)?;
        if let Ok(n) = crate::disk::local_free_space(at) {
            return Ok(n);
        }
        let dir = if m.is_dir() { absolute_lexical(at) } else { self.split(at)?.0 };
        self.probe_free(&dir)
    }

    fn canonical(&self, at: &Path) -> io::Result<PathBuf> {
        let p = absolute_lexical(at);
        self.metadata(&p)?;
        Ok(p)
    }

    fn watchable(&self, _at: &Path) -> bool {
        false
    }

    fn local_path(&self, _at: &Path) -> Option<PathBuf> {
        None
    }
}

/// Where documents picked alone are mounted: `/szn-picked/<16 hex digits>/<name>`, a path no device has.
pub const PICKED: &str = "/szn-picked";

/// A document the user picked alone (a ZIP to import), read only, as the one file of the folder it is mounted at.
/// Nothing beside it can be made or changed: its folder was not granted.
pub struct Picked<P> {
    provider: P,
    dir: PathBuf,
    name: String,
    id: String,
}

impl<P: Provider> Picked<P> {
    /// Whether `at` is the file (else its folder, else an error).
    fn is_file(&self, at: &Path) -> io::Result<bool> {
        let at = absolute_lexical(at);
        if at == self.dir {
            Ok(false)
        } else if at.parent() == Some(self.dir.as_path()) && at.file_name().is_some_and(|n| n == self.name.as_str()) {
            Ok(true)
        } else {
            Err(error(io::ErrorKind::NotFound, format!("{}: no such file", at.display())))
        }
    }

    fn read_only(&self, at: &Path) -> io::Error {
        error(
            io::ErrorKind::PermissionDenied,
            format!("{}: {} was picked alone, to read; to change files there, add its folder", at.display(), self.name),
        )
    }

    fn doc(&self) -> io::Result<Doc> {
        self.provider.stat(&self.id)
    }
}

impl<P: Provider> Backend for Picked<P> {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        if self.is_file(dir)? {
            return Err(error(io::ErrorKind::NotADirectory, format!("{} is not a folder", dir.display())));
        }
        let d = self.doc()?;
        Ok(vec![Entry { name: self.name.clone().into(), kind: Kind::File, meta: Some(d.meta()) }])
    }

    fn metadata(&self, at: &Path) -> io::Result<Metadata> {
        if self.is_file(at)? { self.doc().map(|d| d.meta()) } else { Ok(Metadata::new(Kind::Dir, 0, None)) }
    }

    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata> {
        self.metadata(at)
    }

    fn open(&self, at: &Path) -> io::Result<File> {
        if !self.is_file(at)? {
            return Err(error(io::ErrorKind::IsADirectory, format!("{} is a folder", at.display())));
        }
        let f = self.provider.open(&self.id, Mode::Read)?;
        // A ZIP is read by seeking: an app that hands out a pipe (some cloud drives) cannot be read from.
        if !f.metadata()?.is_file() {
            return Err(error(
                io::ErrorKind::Unsupported,
                format!("{} cannot be read where it is: copy it to this device first", self.name),
            ));
        }
        Ok(f)
    }

    fn open_rw(&self, at: &Path) -> io::Result<File> {
        Err(self.read_only(at))
    }
    fn create_new(&self, at: &Path) -> io::Result<File> {
        Err(self.read_only(at))
    }
    fn create_dir(&self, at: &Path) -> io::Result<()> {
        Err(self.read_only(at))
    }
    fn create_private_dir(&self, at: &Path) -> io::Result<()> {
        Err(self.read_only(at))
    }
    fn rename(&self, from: &Path, _to: &Path) -> io::Result<()> {
        Err(self.read_only(from))
    }
    fn rename_new(&self, from: &Path, _to: &Path) -> io::Result<()> {
        Err(self.read_only(from))
    }
    fn remove_file(&self, at: &Path) -> io::Result<()> {
        Err(self.read_only(at))
    }
    fn remove_dir(&self, at: &Path) -> io::Result<()> {
        Err(self.read_only(at))
    }
    fn remove_dir_all(&self, at: &Path) -> io::Result<()> {
        Err(self.read_only(at))
    }
    fn copy_permissions(&self, _from: &Path, to: &Path) -> io::Result<()> {
        Err(self.read_only(to))
    }
    fn free_space(&self, at: &Path) -> io::Result<u64> {
        Err(self.read_only(at))
    }
    fn canonical(&self, at: &Path) -> io::Result<PathBuf> {
        self.metadata(at)?;
        Ok(absolute_lexical(at))
    }
    fn watchable(&self, _at: &Path) -> bool {
        false
    }
    fn local_path(&self, _at: &Path) -> Option<PathBuf> {
        None
    }
}

/// Mounts a granted folder at its device path `root`, reached through `provider` from its top document `top`; swaps
/// cut short in it are finished first, from the journals in `journals`. Returns what could not be finished (the
/// folder is mounted all the same).
pub fn mount_tree<P: Provider + 'static>(
    provider: P,
    root: PathBuf,
    top: &str,
    journals: PathBuf,
) -> io::Result<Vec<String>> {
    let saf = Saf::new(provider, root.clone(), top.to_owned(), journals)?;
    let problems = saf.recovery_errors();
    super::mount(root, std::sync::Arc::new(saf));
    Ok(problems)
}

/// Mounts a document picked alone, read only, named `name`; returns its path (`/szn-picked/<random>/<name>`).
pub fn mount_picked<P: Provider + 'static>(provider: P, id: &str, name: &str) -> io::Result<PathBuf> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(error(io::ErrorKind::InvalidInput, format!("{name:?} is not a file name")));
    }
    let dir = Path::new(PICKED).join(&crate::staging::random_name("", "")?[..16]);
    let picked = Picked { provider, dir: dir.clone(), name: name.to_owned(), id: id.to_owned() };
    picked.doc()?;
    super::mount(dir.clone(), std::sync::Arc::new(picked));
    Ok(dir.join(name))
}

#[cfg(test)]
mod hunt_a {
    use std::sync::Arc;

    use super::fake::{DirProvider, Fault};
    use super::*;
    use crate::vfs;

    // DATA-33.
    /// A replace (`--replace`) on shared storage that fails after the new file was moved out of the staging folder
    /// (the old file cannot be renamed aside: rename 2; or the new one cannot take the name: rename 3) leaves no
    /// `.szn-new-<hex>` in the album folder: the new file goes back to the staging folder under its own name, and the
    /// journal is removed.
    #[test]
    fn a_failed_swap_from_the_staging_folder_leaves_nothing_behind() {
        for nth in [2, 3] {
            let tmp = tempfile::tempdir().unwrap();
            let real = tmp.path().join("volume");
            std::fs::create_dir_all(real.join("Music/Album/.szn-stage")).unwrap();
            std::fs::write(real.join("Music/Album/01.flac"), b"old").unwrap();
            std::fs::write(real.join("Music/Album/.szn-stage/1.part"), b"new").unwrap();
            let provider = Arc::new(DirProvider::new("fake", &real));
            let music = PathBuf::from(format!("/szn-saf-test/hunt-a3-{nth}/Music"));
            let journals = tmp.path().join("data/tmp/swaps");
            let saf = Saf::new(provider.clone(), music.clone(), "fake:Music".into(), journals.clone()).unwrap();
            vfs::mount(music.clone(), Arc::new(saf));
            provider.inject("rename", nth, Fault::Fail);
            let r = vfs::rename(&music.join("Album/.szn-stage/1.part"), &music.join("Album/01.flac"));
            vfs::unmount(&music);
            assert!(r.is_err(), "rename {nth}: the injected failure");
            let mut names: Vec<String> = std::fs::read_dir(real.join("Music/Album"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            let journals_left = std::fs::read_dir(&journals).map_or(0, |d| d.count());
            assert_eq!(std::fs::read(real.join("Music/Album/01.flac")).unwrap(), b"old", "rename {nth}");
            assert_eq!(names, [".szn-stage", "01.flac"], "rename {nth}");
            assert_eq!(std::fs::read(real.join("Music/Album/.szn-stage/1.part")).unwrap(), b"new", "rename {nth}");
            assert_eq!(journals_left, 0, "rename {nth}");
        }
    }
}
