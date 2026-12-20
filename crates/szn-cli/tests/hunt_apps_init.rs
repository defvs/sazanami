//! Bug hunt (apps, APPS-24): `szn init --recover|--root-key --backup` all or nothing. The setup and the restore of
//! the backup into the new node are one step: when the restore fails, the data dir is left as it was (and the root
//! key file written from the words is not left behind), so that the same command can be run again. It used to leave
//! the node set up without the backup, and the command then refused the folder ("already holds a node").

#![allow(clippy::disallowed_methods, reason = "tests: plain files in a temp dir")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use szn_daemon::config::Config;
use szn_daemon::state::{self, Node, Paths, RootSource};

/// A temp dir on the local disk, deleted when dropped.
struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("szn-hunt-apps-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The names in a folder, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// A node of a new identity (in `old/`): its root key file, its recovery words, and a backup of it.
fn identity_with_backup(tmp: &Path) -> (PathBuf, String, PathBuf) {
    let data = tmp.join("old");
    let key = tmp.join("root.key");
    let r = state::init(&Paths::new(&data), RootSource::New { out: key.clone(), passphrase: None }, None).unwrap();
    let config = data.join("config.toml");
    let node = Node::open(Paths::new(&data), Config::load(&config).unwrap(), config).unwrap();
    let (bytes, _) = szn_daemon::backup::make(&node, false).unwrap();
    let backup = tmp.join("old.szbackup");
    std::fs::write(&backup, bytes).unwrap();
    (key, r.words.unwrap(), backup)
}

/// `szn --data-dir <data> <args>`, with `stdin` on its standard input.
fn szn(data: &Path, args: &[&str], stdin: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_szn"))
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .env_remove("SZN_DATA_DIR")
        .env_remove("SZN_CONFIG")
        .env_remove("SZN_PASSPHRASE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    c.wait_with_output().unwrap()
}

fn said(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Runs `args` on a data dir whose settings file cannot be read, so that the restore after the setup fails: nothing
/// is left; then with the file fixed: the same command works.
fn fails_then_works(tmp: &Path, args: &[&str], stdin: &str, out: Option<&Path>) {
    let data = tmp.join("new");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "not_a_setting = 1\n").unwrap();

    let o = szn(&data, args, stdin);
    assert!(!o.status.success(), "the restore was to fail: {}", said(&o));
    assert!(!Paths::new(&data).holds_node(), "a failed init --backup left a node: {}", said(&o));
    assert_eq!(names(&data), ["config.toml"], "the data dir is as it was");
    if let Some(out) = out {
        assert!(!out.exists(), "the root key file written for a failed init was left");
    }

    std::fs::write(data.join("config.toml"), "mdns = false\nupnp = false\n").unwrap();
    let o = szn(&data, args, stdin);
    assert!(o.status.success(), "the same command again: {}", said(&o));
    assert!(Paths::new(&data).holds_node());
    if let Some(out) = out {
        assert!(out.exists());
    }
}

#[test]
fn hunt_apps_init_recover_with_a_backup_is_all_or_nothing() {
    let tmp = Tmp::new("recover");
    let (_, words, backup) = identity_with_backup(&tmp.0);
    let out = tmp.0.join("restored.key");
    let args = ["init", "--recover", "--root-key-out", out.to_str().unwrap(), "--backup", backup.to_str().unwrap()];
    fails_then_works(&tmp.0, &args, &words, Some(&out));
}

#[test]
fn hunt_apps_init_root_key_with_a_backup_is_all_or_nothing() {
    let tmp = Tmp::new("rootkey");
    let (key, _, backup) = identity_with_backup(&tmp.0);
    let args = ["init", "--root-key", key.to_str().unwrap(), "--backup", backup.to_str().unwrap()];
    fails_then_works(&tmp.0, &args, "", None);
}
