//! The identity part of the first-start setup, and "Add an identity": runs `szn init` (with `--backup` when the user
//! picked a backup to restore), or `szn identity new|join` on the running node; and "Restore a backup…" on the running
//! node (`szn backup restore`). Always with JSON output (`szn` beside the app, else from `PATH`, as for `szn daemon`).
//! The app never touches the store or the keys itself.
//!
//! The recovery words and the passphrase reach `szn` only through its standard input and its environment (never its
//! command line), are never logged or written by the app, and the buffers that held them are wiped once used. The
//! words `szn` prints for a new identity are handed to QML once, for the words screen, which drops them when the user
//! goes on.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::conn::{Local, szn_binary};

/// Text that must not stay in memory: wiped when dropped.
#[derive(Default)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: String) -> Self {
        Self(s)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.0).into_bytes());
    }
}

/// Overwrites bytes with zeros before they are freed.
pub fn wipe(mut b: Vec<u8>) {
    b.fill(0);
    std::hint::black_box(&b);
}

/// Where the identity comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A new root key, written to the file chosen, with its words shown.
    New,
    /// The 24 recovery words: the root key file is written back to the file chosen.
    Words,
    /// An existing root key file.
    File,
}

impl Source {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "new" => Ok(Self::New),
            "words" => Ok(Self::Words),
            "file" => Ok(Self::File),
            _ => bail!("unknown source {s}"),
        }
    }
}

/// What to make.
pub struct Request {
    /// Another identity on the running node (`szn identity`), else the node itself (`szn init`).
    pub identity: bool,
    pub source: Source,
    /// The root key file: written (new, words) or read (file).
    pub file: PathBuf,
    /// Empty: none.
    pub passphrase: Secret,
    /// With `Source::Words`.
    pub words: Secret,
    /// A backup file to restore into the new node (`szn init … --backup`): the node itself, from words or a file.
    pub backup: Option<PathBuf>,
    /// With `backup`: revoke the device keys of the install that made it, keeping what they signed.
    pub revoke_old: bool,
}

/// What `szn` made.
pub struct Made {
    /// The identity (`szn1…`).
    pub key: String,
    /// The root key file written, if any.
    pub root_key_file: String,
    /// The recovery words of a new identity.
    pub words: Secret,
    /// What the backup's restore did (`szn init --backup`'s `restored`), as JSON text; empty without a backup.
    pub restored: String,
}

/// A restore into the running node (`szn backup restore`).
pub struct Restore {
    /// The backup file.
    pub backup: PathBuf,
    /// Where the root key comes from: `Words` or `File`.
    pub source: Source,
    /// The root key file (with `Source::File`).
    pub file: PathBuf,
    /// The root key file's passphrase (with `Source::File`; empty: none).
    pub passphrase: Secret,
    /// With `Source::Words`.
    pub words: Secret,
    /// Also the backup's settings.
    pub settings: bool,
    /// Also its library folders and their sharing.
    pub folders: bool,
    /// Revoke the install that made it.
    pub revoke_old: bool,
}

/// The first of `~/sazanami-root.key` (as `szn init`), `~/sazanami-root-2.key`, … that does not exist.
pub fn default_root_file() -> PathBuf {
    root_file_names().find(|p| !p.exists()).unwrap_or_else(|| root_file_names().next().unwrap_or_default())
}

/// The first of the default root key file names that is a file.
pub fn found_root_file() -> Option<PathBuf> {
    root_file_names().find(|p| p.is_file())
}

/// `~/sazanami-root.key`, `~/sazanami-root-2.key`, … up to 999.
fn root_file_names() -> impl Iterator<Item = PathBuf> {
    let home = szn_daemon::config::default_root_key_dir().unwrap_or_default();
    (1..1000)
        .map(move |n| home.join(if n == 1 { "sazanami-root.key".to_owned() } else { format!("sazanami-root-{n}.key") }))
}

/// Whether a root key file has a passphrase (only its first bytes are read).
pub fn locked(file: &Path) -> bool {
    szn_daemon::keys::root_is_encrypted(file).unwrap_or(false)
}

/// Runs `szn` for the request and returns what it made.
pub fn make(local: &Local, r: Request) -> Result<Made> {
    let file = absolute(&r.file)?;
    match r.source {
        Source::New | Source::Words if file.exists() => bail!("{} exists", file.display()),
        Source::File if !file.is_file() => bail!("{}: no such file", file.display()),
        _ => {}
    }
    if r.source == Source::Words && r.words.is_empty() {
        bail!("no recovery words");
    }
    let backup = match &r.backup {
        Some(_) if r.identity || r.source == Source::New => {
            bail!("a backup restores into a node of an existing identity")
        }
        Some(b) => Some(backup_file(b)?),
        None => None,
    };
    let mut args: Vec<OsString> = Vec::new();
    let with_passphrase = r.source != Source::File && !r.passphrase.is_empty();
    match (r.identity, r.source) {
        (false, _) => args.push("init".into()),
        (true, Source::New) => args.extend(["identity".into(), "new".into()]),
        (true, _) => args.extend(["identity".into(), "join".into()]),
    }
    match r.source {
        Source::New => args.extend(["--root-key-out".into(), file.clone().into_os_string()]),
        Source::Words => args.extend(["--recover".into(), "--root-key-out".into(), file.clone().into_os_string()]),
        Source::File => args.extend(["--root-key".into(), file.clone().into_os_string()]),
    }
    if with_passphrase {
        args.push("--passphrase".into());
    }
    if let Some(b) = backup {
        args.extend(["--backup".into(), b.into_os_string()]);
        if r.revoke_old {
            args.push("--revoke-old".into());
        }
    }
    let words = (r.source == Source::Words).then_some(&r.words);
    let mut v = run_szn(local, &args, &r.passphrase, words)?;
    // The report holds no secret (keys, paths and counts).
    let restored = match v.get_mut("restored").map(Value::take) {
        Some(x @ Value::Object(_)) => x.to_string(),
        _ => String::new(),
    };
    let key = v.get("identity").or_else(|| v.get("key")).and_then(Value::as_str).unwrap_or_default().to_owned();
    if key.is_empty() {
        bail!("szn gave no identity");
    }
    let root_key_file = v.get("root_key_file").and_then(Value::as_str).unwrap_or_default().to_owned();
    let words = match v.get("words") {
        Some(Value::String(w)) if r.source == Source::New => Secret::new(w.clone()),
        _ => Secret::default(),
    };
    forget(v);
    Ok(Made { key, root_key_file, words, restored })
}

/// Restores a backup file into the running node (`szn backup restore`): the words go to `szn`'s standard input, the
/// root key file's passphrase in its environment. `szn` opens and checks the file whole before the node gets
/// anything. Answers the report as JSON text.
pub fn restore(local: &Local, r: Restore) -> Result<String> {
    let backup = backup_file(&r.backup)?;
    let mut args: Vec<OsString> = vec!["backup".into(), "restore".into(), backup.into_os_string()];
    match r.source {
        Source::Words if r.words.is_empty() => bail!("no recovery words"),
        Source::Words => {}
        Source::File => {
            let file = absolute(&r.file)?;
            if !file.is_file() {
                bail!("{}: no such file", file.display());
            }
            args.extend(["--root-key".into(), file.into_os_string()]);
        }
        Source::New => bail!("a backup restores into an existing identity"),
    }
    for (on, flag) in [(r.settings, "--settings"), (r.folders, "--folders"), (r.revoke_old, "--revoke-old")] {
        if on {
            args.push(flag.into());
        }
    }
    let none = Secret::default();
    let passphrase = if r.source == Source::File { &r.passphrase } else { &none };
    let words = (r.source == Source::Words).then_some(&r.words);
    let v = run_szn(local, &args, passphrase, words)?;
    if !v.is_object() {
        bail!("szn gave no report");
    }
    Ok(v.to_string())
}

/// Where "Save a backup…" offers to write: `dir` (the automatic copies' folder), else the home folder, with the name
/// the daemon gives its copies (`sazanami-backup-YYYY-MM-DD-HHMMSS.szbackup`, UTC).
pub fn default_backup_file(dir: &str) -> PathBuf {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let dir = match dir.trim() {
        "" => dirs::home_dir().unwrap_or_default(),
        d => expand(Path::new(d)),
    };
    dir.join(szn_daemon::backup::file_name(ms))
}

/// A backup file to read: absolute, and a file.
fn backup_file(p: &Path) -> Result<PathBuf> {
    if p.as_os_str().is_empty() {
        bail!("no backup file");
    }
    let p = std::path::absolute(expand(p))?;
    if !p.is_file() {
        bail!("{}: no such file", p.display());
    }
    Ok(p)
}

/// `~/…` from the home folder.
fn expand(p: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        Err(_) => p.to_path_buf(),
    }
}

/// Revokes a device of an identity (`szn device revoke <device> --root-key <file> --keep-all`): the root key file is
/// the identity's, its passphrase goes in `SZN_PASSPHRASE`. Every entry the device signed so far stays valid; what it
/// signs afterwards is refused everywhere. Answers the revoke entry's ID.
pub fn revoke(local: &Local, device: &str, file: &Path, passphrase: Secret) -> Result<String> {
    let file = absolute(file)?;
    if !file.is_file() {
        bail!("{}: no such file", file.display());
    }
    if device.trim().is_empty() {
        bail!("no device");
    }
    let args: Vec<OsString> = vec![
        "device".into(),
        "revoke".into(),
        device.trim().into(),
        "--root-key".into(),
        file.into_os_string(),
        "--keep-all".into(),
    ];
    let v = run_szn(local, &args, &passphrase, None)?;
    let id = v.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
    forget(v);
    Ok(id)
}

fn absolute(p: &Path) -> Result<PathBuf> {
    if p.as_os_str().is_empty() {
        bail!("no root key file");
    }
    Ok(std::path::absolute(expand(p))?)
}

/// Runs `szn --json [--data-dir …] [--config …] <args>` and parses what it prints. The passphrase is always in its
/// environment (empty for none), so `szn` never asks at a terminal; the words go to its standard input.
fn run_szn(local: &Local, args: &[OsString], passphrase: &Secret, words: Option<&Secret>) -> Result<Value> {
    let szn = szn_binary().ok_or_else(|| anyhow!("no `szn` beside this app or on PATH"))?;
    let mut cmd = crate::conn::command(&szn);
    cmd.arg("--json");
    if local.given {
        cmd.arg("--data-dir").arg(&local.data_dir);
    }
    if let Some(c) = &local.config {
        cmd.arg("--config").arg(c);
    }
    cmd.args(args)
        .env("SZN_PASSPHRASE", passphrase.as_str())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().with_context(|| format!("starting {}", szn.display()))?;
    drop(cmd);
    if let Some(mut stdin) = child.stdin.take()
        && let Some(w) = words
    {
        // A closed pipe (szn stopped early) shows as szn's own error below.
        let _ = stdin.write_all(w.as_str().as_bytes());
    }
    let out = child.wait_with_output().context("running szn")?;
    let stdout = Secret::new(String::from_utf8(out.stdout).unwrap_or_else(|e| {
        wipe(e.into_bytes());
        String::new()
    }));
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
        let msg = line.strip_prefix("szn: ").unwrap_or(line).trim();
        if msg.is_empty() {
            bail!("szn stopped ({})", out.status);
        }
        bail!("{msg}");
    }
    serde_json::from_str(stdout.as_str()).map_err(|_| anyhow!("szn printed no JSON"))
}

/// Wipes the strings of a JSON value before freeing it.
fn forget(v: Value) {
    match v {
        Value::String(s) => wipe(s.into_bytes()),
        Value::Array(a) => a.into_iter().for_each(forget),
        Value::Object(o) => o.into_iter().for_each(|(k, v)| {
            wipe(k.into_bytes());
            forget(v);
        }),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_and_paths() {
        assert_eq!(Source::parse("words").unwrap(), Source::Words);
        assert!(Source::parse("other").is_err());
        assert!(absolute(Path::new("")).is_err());
        let home = dirs::home_dir().unwrap();
        assert_eq!(absolute(Path::new("~/k.key")).unwrap(), home.join("k.key"));
        assert!(default_root_file().starts_with(&home));
    }

    #[test]
    fn an_existing_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("szn-app-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("root.key");
        std::fs::write(&file, b"x").unwrap();
        let local = Local { data_dir: dir.join("data"), given: true, config: None };
        for source in [Source::New, Source::Words] {
            let r = Request {
                identity: false,
                source,
                file: file.clone(),
                passphrase: Secret::default(),
                words: Secret::new("w".into()),
                backup: None,
                revoke_old: false,
            };
            let e = make(&local, r).err().unwrap();
            assert!(e.to_string().ends_with("exists"), "{e}");
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_files_checked_before_szn() {
        let dir = std::env::temp_dir().join(format!("szn-app-backup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Named as the daemon names its copies; in the home folder without a folder.
        let f = default_backup_file(&dir.display().to_string());
        let name = f.file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(f.parent().unwrap(), dir);
        assert!(name.starts_with("sazanami-backup-") && name.ends_with(".szbackup") && name.len() == 42, "{name}");
        assert_eq!(default_backup_file(" ").parent().unwrap(), dirs::home_dir().unwrap());
        assert_eq!(backup_file(Path::new("")).unwrap_err().to_string(), "no backup file");
        let missing = dir.join("none.szbackup");
        assert!(backup_file(&missing).unwrap_err().to_string().ends_with("none.szbackup: no such file"));
        let local = Local { data_dir: dir.join("data"), given: true, config: None };
        // A new identity has no backup; nothing is run.
        let r = Request {
            identity: false,
            source: Source::New,
            file: dir.join("root.key"),
            passphrase: Secret::default(),
            words: Secret::default(),
            backup: Some(missing.clone()),
            revoke_old: false,
        };
        assert!(make(&local, r).err().expect("refused").to_string().starts_with("a backup restores into"));
        let restore_req = |source, words: &str, backup: &Path| Restore {
            backup: backup.to_path_buf(),
            source,
            file: dir.join("root.key"),
            passphrase: Secret::default(),
            words: Secret::new(words.into()),
            settings: false,
            folders: false,
            revoke_old: false,
        };
        let e = restore(&local, restore_req(Source::Words, "w", &missing)).unwrap_err();
        assert!(e.to_string().ends_with("no such file"), "{e}");
        let file = dir.join("b.szbackup");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            restore(&local, restore_req(Source::Words, "", &file)).unwrap_err().to_string(),
            "no recovery words"
        );
        let e = restore(&local, restore_req(Source::File, "", &file)).unwrap_err();
        assert!(e.to_string().ends_with("root.key: no such file"), "{e}");
        assert!(!local.data_dir.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
