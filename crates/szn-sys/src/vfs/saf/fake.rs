//! A [`Provider`] over a real folder that answers as the device's storage provider does
//! (`ExternalStorageProvider` on Android 8 to 16), for tests on any machine: IDs `<root id>:<path>`, a taken name
//! (case ignored, as shared storage does) becomes `name (1)` on create and rename, a move onto a taken name fails,
//! names lose the characters FAT refuses, and no modes, links or free space. Calls are counted, and one can be made
//! to fail or to panic (an app killed in the middle).

#![allow(clippy::disallowed_methods, reason = "the fake provider's own folder")]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use super::{Doc, Mode, Provider, child_id};

/// What a call does when it is reached ([`DirProvider::inject`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Returns an error.
    Fail,
    /// Panics before doing anything: the app killed at that point.
    Panic,
}

/// A storage provider over the real folder `dir`, as the volume `root` (`fake:` IDs for `root` = `fake`).
pub struct DirProvider {
    root: String,
    dir: PathBuf,
    calls: Mutex<BTreeMap<&'static str, usize>>,
    fault: Mutex<Option<(&'static str, usize, Fault)>>,
}

impl DirProvider {
    /// The volume `root` (its ID without the colon) at the real folder `dir`.
    pub fn new(root: &str, dir: &Path) -> Self {
        DirProvider {
            root: root.to_owned(),
            dir: dir.to_path_buf(),
            calls: Mutex::new(BTreeMap::new()),
            fault: Mutex::new(None),
        }
    }

    /// The ID of a path below the volume (`Music/a` → `fake:Music/a`).
    pub fn id_of(&self, rel: &str) -> String {
        format!("{}:{rel}", self.root)
    }

    /// How many times each call was made.
    pub fn calls(&self) -> BTreeMap<&'static str, usize> {
        self.calls.lock().unwrap().clone()
    }

    /// The calls made so far, all kinds.
    pub fn total_calls(&self) -> usize {
        self.calls.lock().unwrap().values().sum()
    }

    /// Makes the `nth` (1 = the next) call named `op` (`children`, `stat`, `open`, `create`, `rename`, `move_to`,
    /// `delete`) do `fault`.
    pub fn inject(&self, op: &'static str, nth: usize, fault: Fault) {
        *self.fault.lock().unwrap() = Some((op, nth, fault));
    }

    fn enter(&self, op: &'static str) -> io::Result<()> {
        *self.calls.lock().unwrap().entry(op).or_default() += 1;
        let mut f = self.fault.lock().unwrap();
        if let Some((o, n, fault)) = *f
            && o == op
        {
            if n > 1 {
                *f = Some((o, n - 1, fault));
            } else {
                *f = None;
                drop(f);
                match fault {
                    Fault::Fail => return Err(io::Error::other(format!("{op}: injected failure"))),
                    Fault::Panic => panic!("{op}: injected crash"),
                }
            }
        }
        Ok(())
    }

    fn path(&self, id: &str) -> io::Result<PathBuf> {
        let rel = id
            .strip_prefix(&self.root)
            .and_then(|r| r.strip_prefix(':'))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no document {id}")))?;
        let mut p = self.dir.clone();
        for c in rel.split('/').filter(|c| !c.is_empty()) {
            if c == "." || c == ".." {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("bad document {id}")));
            }
            p.push(c);
        }
        Ok(p)
    }

    fn id(&self, path: &Path) -> String {
        let rel = path.strip_prefix(&self.dir).unwrap_or(path);
        let rel: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        self.id_of(&rel.join("/"))
    }

    fn doc(&self, path: &Path) -> io::Result<Doc> {
        let m = fs::metadata(path)?;
        let mtime_ms = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Doc { id: self.id(path), name, dir: m.is_dir(), len: if m.is_dir() { 0 } else { m.len() }, mtime_ms })
    }

    /// The name in `dir` that matches `name` ignoring case, as shared storage finds it.
    fn taken(dir: &Path, name: &str) -> bool {
        let lower = name.to_lowercase();
        fs::read_dir(dir)
            .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase() == lower))
            .unwrap_or(false)
    }

    /// `FileUtils.buildUniqueFile`: the name, or `name (N).ext` (`name (N)` for a folder) when taken.
    fn unique(dir: &Path, is_dir: bool, name: &str) -> io::Result<String> {
        if !Self::taken(dir, name) {
            return Ok(name.to_owned());
        }
        let (base, ext) = match name.rfind('.') {
            Some(i) if i > 0 && !is_dir => (&name[..i], &name[i..]),
            _ => (name, ""),
        };
        for n in 1..32 {
            let c = format!("{base} ({n}){ext}");
            if !Self::taken(dir, &c) {
                return Ok(c);
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "failed to create unique file"))
    }
}

/// `FileUtils.buildValidFatFilename`: the characters FAT refuses become `_`, at most 255 bytes.
pub fn fat_name(name: &str) -> String {
    let mut out: String =
        name.chars().map(|c| if c < ' ' || c == '\u{7f}' || "\"*/:<>?\\|".contains(c) { '_' } else { c }).collect();
    while out.len() > 255 {
        out.pop();
    }
    out
}

impl Provider for DirProvider {
    fn children(&self, dir: &str) -> io::Result<Vec<Doc>> {
        self.enter("children")?;
        let p = self.path(dir)?;
        let mut out = Vec::new();
        for e in fs::read_dir(&p)? {
            out.push(self.doc(&e?.path())?);
        }
        Ok(out)
    }

    fn stat(&self, id: &str) -> io::Result<Doc> {
        self.enter("stat")?;
        self.doc(&self.path(id)?)
    }

    fn open(&self, id: &str, mode: Mode) -> io::Result<File> {
        self.enter("open")?;
        let p = self.path(id)?;
        if p.is_dir() {
            return Err(io::Error::new(io::ErrorKind::IsADirectory, format!("{id} is a directory")));
        }
        match mode {
            Mode::Read => File::open(&p),
            Mode::ReadWrite => OpenOptions::new().read(true).write(true).open(&p),
            Mode::Truncate => OpenOptions::new().read(true).write(true).truncate(true).open(&p),
        }
    }

    fn create(&self, parent: &str, dir: bool, name: &str) -> io::Result<String> {
        self.enter("create")?;
        let p = self.path(parent)?;
        let name = Self::unique(&p, dir, &fat_name(name))?;
        let at = p.join(&name);
        if dir {
            fs::create_dir(&at)?;
        } else {
            OpenOptions::new().write(true).create_new(true).open(&at)?;
        }
        Ok(child_id(parent, &name))
    }

    fn rename(&self, id: &str, name: &str) -> io::Result<String> {
        self.enter("rename")?;
        let from = self.path(id)?;
        let dir = from.parent().ok_or_else(|| io::Error::other("no parent"))?.to_path_buf();
        fs::metadata(&from)?;
        let name = fat_name(name);
        if from.file_name().is_some_and(|n| n == name.as_str()) {
            return Ok(id.to_owned());
        }
        let name = Self::unique(&dir, from.is_dir(), &name)?;
        fs::rename(&from, dir.join(&name))?;
        Ok(self.id(&dir.join(&name)))
    }

    fn move_to(&self, id: &str, from: &str, to: &str) -> io::Result<String> {
        self.enter("move_to")?;
        let src = self.path(id)?;
        if src.parent() != Some(self.path(from)?.as_path()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{id} is not in {from}")));
        }
        let name = src.file_name().ok_or_else(|| io::Error::other("no name"))?.to_string_lossy().into_owned();
        let dst_dir = self.path(to)?;
        if Self::taken(&dst_dir, &name) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("Already exists {name}")));
        }
        fs::rename(&src, dst_dir.join(&name))?;
        Ok(child_id(to, &name))
    }

    fn delete(&self, id: &str) -> io::Result<()> {
        self.enter("delete")?;
        let p = self.path(id)?;
        if fs::symlink_metadata(&p)?.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) }
    }
}
