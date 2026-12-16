//! A folder of files named by a 32-byte key, capped in total size, least recently used out first: the base of the
//! materialised track cache and the outboard cache. The folder must be on a local disk (the data dir, SPEC §10).

#![allow(clippy::disallowed_methods, reason = "caches in the data folder")]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use szn_model::Result;

fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(k)
}

#[derive(Default)]
struct State {
    /// Size and last use of each file.
    entries: HashMap<[u8; 32], (u64, u64)>,
    total: u64,
    tick: u64,
}

/// See the module documentation.
pub struct DirCache {
    dir: PathBuf,
    ext: &'static str,
    cap: u64,
    state: Mutex<State>,
    busy: Mutex<HashMap<[u8; 32], Arc<Mutex<()>>>>,
}

const TEMP_PREFIX: &str = ".tmp-";

impl DirCache {
    /// Opens (creating it if needed) a cache of `<hex key>.<ext>` files in `dir`, of at most `cap` bytes. Files
    /// left half-written by an earlier run are deleted; the others count as used in modification time order.
    pub fn open(dir: &Path, ext: &'static str, cap: u64) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let mut found = Vec::new();
        for e in fs::read_dir(dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(TEMP_PREFIX) {
                let _ = fs::remove_file(e.path());
                continue;
            }
            let Some(stem) = name.strip_suffix(ext).and_then(|s| s.strip_suffix('.')) else { continue };
            let Some(key) = unhex(stem) else { continue };
            let m = e.metadata()?;
            found.push((m.modified().ok(), key, m.len()));
        }
        found.sort();
        let mut st = State::default();
        for (_, key, len) in found {
            st.tick += 1;
            st.entries.insert(key, (len, st.tick));
            st.total += len;
        }
        let c = Self { dir: dir.to_path_buf(), ext, cap, state: Mutex::new(st), busy: Mutex::new(HashMap::new()) };
        c.evict(None);
        Ok(c)
    }

    /// The path a key's file has (whether it exists or not).
    pub fn path(&self, key: &[u8; 32]) -> PathBuf {
        self.dir.join(format!("{}.{}", hex(key), self.ext))
    }

    /// Whether the key's file is held.
    pub fn contains(&self, key: &[u8; 32]) -> bool {
        self.state.lock().unwrap().entries.contains_key(key)
    }

    /// The key's file, if held, marked as just used.
    pub fn get(&self, key: &[u8; 32]) -> Option<PathBuf> {
        let mut st = self.state.lock().unwrap();
        st.tick += 1;
        let tick = st.tick;
        let e = st.entries.get_mut(key)?;
        e.1 = tick;
        Some(self.path(key))
    }

    /// A lock for making the key's file, so that one thread makes it while the others wait.
    pub fn making(&self, key: &[u8; 32]) -> Arc<Mutex<()>> {
        self.busy.lock().unwrap().entry(*key).or_default().clone()
    }

    /// Drops the lock of [`DirCache::making`] once no one holds it.
    pub fn made(&self, key: &[u8; 32]) {
        let mut b = self.busy.lock().unwrap();
        if b.get(key).is_some_and(|l| Arc::strong_count(l) == 1) {
            b.remove(key);
        }
    }

    /// A new temporary file in the folder, to be committed with [`DirCache::commit`] or dropped.
    pub fn temp(&self) -> Result<tempfile::NamedTempFile> {
        Ok(tempfile::Builder::new().prefix(TEMP_PREFIX).tempfile_in(&self.dir)?)
    }

    /// Moves a finished temporary file into place as the key's file, and makes room for it.
    pub fn commit(&self, key: &[u8; 32], tmp: tempfile::NamedTempFile) -> Result<PathBuf> {
        tmp.as_file().sync_all()?;
        let len = tmp.as_file().metadata()?.len();
        let path = self.path(key);
        tmp.persist(&path).map_err(|e| e.error)?;
        {
            let mut st = self.state.lock().unwrap();
            st.tick += 1;
            let tick = st.tick;
            if let Some((old, _)) = st.entries.insert(*key, (len, tick)) {
                st.total -= old;
            }
            st.total += len;
        }
        self.evict(Some(key));
        Ok(path)
    }

    /// Forgets and deletes the key's file.
    pub fn remove(&self, key: &[u8; 32]) {
        let mut st = self.state.lock().unwrap();
        if let Some((len, _)) = st.entries.remove(key) {
            st.total -= len;
            let _ = fs::remove_file(self.path(key));
        }
    }

    /// Bytes held.
    pub fn total(&self) -> u64 {
        self.state.lock().unwrap().total
    }

    /// The most bytes held.
    pub fn cap(&self) -> u64 {
        self.cap
    }

    /// The keys held.
    pub fn keys(&self) -> Vec<[u8; 32]> {
        self.state.lock().unwrap().entries.keys().copied().collect()
    }

    fn evict(&self, keep: Option<&[u8; 32]>) {
        let mut st = self.state.lock().unwrap();
        while st.total > self.cap {
            let oldest = st.entries.iter().filter(|(k, _)| Some(*k) != keep).min_by_key(|(_, v)| v.1).map(|(k, _)| *k);
            let Some(k) = oldest else { break };
            let (len, _) = st.entries.remove(&k).unwrap();
            st.total -= len;
            let _ = fs::remove_file(self.path(&k));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn lru_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let c = DirCache::open(dir.path(), "bin", 250).unwrap();
        let put = |k: u8, n: usize| {
            let mut t = c.temp().unwrap();
            t.write_all(&vec![k; n]).unwrap();
            c.commit(&[k; 32], t).unwrap();
        };
        put(1, 100);
        put(2, 100);
        assert!(c.get(&[1; 32]).is_some());
        put(3, 100);
        // 2 was used least recently.
        assert!(c.contains(&[1; 32]) && !c.contains(&[2; 32]) && c.contains(&[3; 32]));
        assert!(!c.path(&[2; 32]).exists());
        assert_eq!(c.total(), 200);
        // A file bigger than the cap is kept until the next one comes.
        put(4, 300);
        assert!(c.contains(&[4; 32]) && !c.contains(&[1; 32]));
        drop(c);
        std::fs::write(dir.path().join(".tmp-left"), b"x").unwrap();
        let c = DirCache::open(dir.path(), "bin", 1000).unwrap();
        assert!(c.contains(&[4; 32]));
        assert_eq!(c.total(), 300);
        assert!(!dir.path().join(".tmp-left").exists());
        c.remove(&[4; 32]);
        assert_eq!(c.total(), 0);
    }
}
