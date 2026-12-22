//! Backups (SPEC §10, Backups) from the app: a backup file the user picked, or the one Android's own backup brought
//! back, opened with the identity's root key and restored into the running node; and the node's backup written to a
//! document the user made.
//!
//! The steps of a restore are separate calls (the file, then the key, then what to put back), so what they need is
//! held here, in this library's memory: the file as read, the root key (the one the first start's words or key file
//! gave, or the one given to open the file) and the opened contents. The root key never reaches Kotlin; it is wiped
//! (with the opened contents) once the restore is done, or when the app drops the restore ([`Held::wipe`]).

use std::fmt::Display;
use std::io::Read;
use std::path::Path;

use szn_daemon::backup::format::{self, OpenError, Opened};
use szn_daemon::backup::restore::{self, RestoreOptions};
use szn_daemon::client::Client;
use szn_model::{KeyRole, PublicKey, SecretKey, fingerprint, key_from_text, key_to_text};
use zeroize::Zeroize;

use crate::identity::{key_of_file, key_of_words};
use crate::{SznError, fd};

/// The largest backup file read: the largest payload the format takes, and room for its header and encryption.
const FILE_MAX: u64 = format::MAX_PAYLOAD + (1 << 20);

/// A backup file as its first lines name it, before it is opened.
#[derive(Clone, Debug, uniffi::Record)]
pub struct BackupFile {
    /// The identity it is for (`szn1…`).
    pub identity: String,
    /// That identity's fingerprint.
    pub fingerprint: String,
    /// The file's size in bytes.
    pub size: u64,
}

/// What an opened backup holds.
#[derive(Clone, Debug, uniffi::Record)]
pub struct BackupContents {
    /// When it was made (Unix ms).
    pub made: u64,
    /// The version of Sazanami that made it.
    pub app: String,
    /// The system it was made on (`linux`, `macos`, `windows`, `android`).
    pub platform: String,
    /// The follows.
    pub follows: u64,
    /// The author limits.
    pub limits: u64,
    /// The groups.
    pub groups: u64,
    /// The library folders.
    pub folders: u64,
    /// The other identities.
    pub identities: u64,
    /// The settings set.
    pub settings: u64,
    /// The entries.
    pub entries: u64,
    /// The small files other than keep lists were left out.
    pub blobs_left_out: bool,
}

/// A restore in progress: what the steps hand on to each other.
#[derive(Default)]
pub(crate) struct Held {
    /// The identity's root key.
    root: Option<SecretKey>,
    /// The backup file, as read.
    file: Option<Vec<u8>>,
    /// The file, opened with `root`.
    opened: Option<Opened>,
}

impl Held {
    /// Keeps the root key the first start's words or key file gave, for the restore step that follows; a restore
    /// begun before is dropped.
    pub(crate) fn hold_root(&mut self, root: SecretKey) {
        self.wipe();
        self.root = Some(root);
    }

    /// Whether a root key is held.
    pub(crate) fn holds_root(&self) -> bool {
        self.root.is_some()
    }

    /// Drops everything: the root key's bytes and the opened contents are wiped.
    pub(crate) fn wipe(&mut self) {
        // SecretKey wipes its bytes when dropped.
        self.root = None;
        self.drop_file();
    }

    fn drop_file(&mut self) {
        // The file is encrypted; what it holds, once opened, is wiped.
        self.file = None;
        if let Some(mut o) = self.opened.take() {
            o.sealed.zeroize();
        }
    }

    /// Takes a backup file in, checking its first lines: it must be a backup this version reads, of `expected` when
    /// known (the identity of the root key held, else of the running node). A file taken before is dropped; a root
    /// key held is kept.
    pub(crate) fn load(&mut self, bytes: Vec<u8>, node: Option<PublicKey>) -> Result<BackupFile, SznError> {
        self.drop_file();
        let (identity, _) = format::peek(&bytes).map_err(bad)?;
        let expected = self.root.as_ref().map(SecretKey::public).or(node);
        if let Some(given) = expected
            && given != identity
        {
            return Err(bad(OpenError::OtherIdentity { file: identity, given }));
        }
        let size = bytes.len() as u64;
        self.file = Some(bytes);
        Ok(BackupFile {
            identity: key_to_text(&identity, KeyRole::Identity),
            fingerprint: fingerprint(&identity, KeyRole::Identity),
            size,
        })
    }

    /// Opens the file taken in with the root key held.
    pub(crate) fn open_held(&mut self) -> Result<BackupContents, SznError> {
        let root = self.root.take().ok_or_else(|| SznError::Failed("No root key in hand.".into()))?;
        self.open(root)
    }

    /// Opens the file taken in with a root key given now; the key is held for the restore when it opens it. A root
    /// key held before stays when this one does not open the file.
    pub(crate) fn open(&mut self, root: SecretKey) -> Result<BackupContents, SznError> {
        let file = self.file.as_deref().ok_or_else(|| SznError::Failed("No backup file picked.".into()))?;
        match format::open(file, &root) {
            Ok(o) => {
                let c = contents(&o);
                if let Some(mut old) = self.opened.replace(o) {
                    old.sealed.zeroize();
                }
                self.root = Some(root);
                Ok(c)
            }
            Err(e) => {
                if self.root.is_none() && !matches!(e, OpenError::OtherIdentity { .. }) {
                    // The key is the identity's: it still opens another file of it.
                    self.root = Some(root);
                }
                Err(bad(e))
            }
        }
    }

    /// Restores the opened backup into the running node at `c`, then wipes everything; returns the report (JSON).
    /// On a failure everything stays, so the restore can be tried again.
    pub(crate) fn restore(&mut self, c: &Client, o: RestoreOptions) -> Result<String, SznError> {
        let (Some(opened), Some(root)) = (self.opened.as_ref(), self.root.as_ref()) else {
            return Err(SznError::Failed("No backup opened.".into()));
        };
        let report = restore::restore(c, opened, root, &o).map_err(|e| SznError::Failed(sentence(format!("{e:#}"))))?;
        self.wipe();
        Ok(report.to_string())
    }
}

/// What an opened backup holds, counted.
fn contents(o: &Opened) -> BackupContents {
    let b = &o.backup;
    let n = |x: usize| x as u64;
    BackupContents {
        made: b.made,
        app: b.app.clone(),
        platform: b.platform.clone(),
        follows: n(b.follows.len()),
        limits: n(b.limits.len()),
        groups: n(b.groups.len()),
        folders: n(b.folders.len()),
        identities: n(b.identities.len()),
        settings: n(b.settings.len()),
        entries: n(b.entries.len()),
        blobs_left_out: b.blobs_left_out,
    }
}

/// A message as a sentence: a capital first letter and a full stop.
fn sentence(m: impl Display) -> String {
    let m = m.to_string();
    let mut c = m.chars();
    let mut s = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect::<String>(),
        None => return m,
    };
    if !s.ends_with(['.', '!', '?']) {
        s.push('.');
    }
    s
}

fn bad(e: OpenError) -> SznError {
    SznError::BadBackup(sentence(e))
}

/// Reads a backup file from a descriptor (closed here).
pub(crate) fn read_fd(fd: i32) -> Result<Vec<u8>, SznError> {
    let f = fd::adopt(fd)?;
    read_capped(f)
}

/// Reads a backup file from a path (Android's backup brought it back into the app's files).
#[allow(clippy::disallowed_methods, reason = "a file in the app's own folders")]
pub(crate) fn read_path(path: &Path) -> Result<Vec<u8>, SznError> {
    let f = std::fs::File::open(path).map_err(|e| SznError::Failed(format!("{}: {e}", path.display())))?;
    read_capped(f)
}

fn read_capped(f: std::fs::File) -> Result<Vec<u8>, SznError> {
    let mut bytes = Vec::new();
    f.take(FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| SznError::Failed(format!("reading the backup file: {e}")))?;
    if bytes.len() as u64 > FILE_MAX {
        return Err(bad(OpenError::Damaged("it is larger than a backup can be".into())));
    }
    Ok(bytes)
}

/// The root key of 24 recovery words; the words' text is wiped.
pub(crate) fn key_of_words_wiped(mut words: String) -> Result<SecretKey, SznError> {
    let key = key_of_words(&words);
    words.zeroize();
    key
}

/// The root key of a root key file behind a descriptor (closed here).
pub(crate) fn key_of_key_file(fd: i32, pass: Option<String>) -> Result<SecretKey, SznError> {
    let mut bytes = fd::read_key_file(fd::adopt(fd)?)?;
    let key = key_of_file(&bytes, pass.clone());
    bytes.zeroize();
    if let Some(mut p) = pass {
        p.zeroize();
    }
    key
}

/// The running node's main identity.
pub(crate) fn node_identity(c: &Client) -> Option<PublicKey> {
    let v = c.get("/api/status").ok()?;
    key_from_text(v["identity"].as_str()?, KeyRole::Identity).ok()
}

/// Writes the running node's backup (with the small files or not) to an adopted descriptor (closed here); returns its
/// size.
pub(crate) fn save(c: &Client, f: std::fs::File, blobs: bool) -> Result<u64, SznError> {
    let bytes = c
        .get_bytes(&format!("/api/backup/file?blobs={blobs}"))
        .map_err(|e| SznError::Failed(sentence(format!("{e:#}"))))?;
    fd::write_file(f, &bytes, "the backup file")?;
    Ok(bytes.len() as u64)
}

/// The name a backup made now gets (`sazanami-backup-YYYY-MM-DD-HHMMSS.szbackup`, UTC), for the save picker.
#[uniffi::export]
pub fn backup_file_name() -> String {
    szn_daemon::backup::file_name(szn_daemon::state::now_ms())
}

/// A setting of a restore's report (`settings` of `POST /api/backup/restore`'s answer) by its name on the Settings
/// pages, as the desktop app names it (`szn_daemon::backup::names`).
#[uniffi::export]
pub fn backup_setting_name(key: String) -> String {
    szn_daemon::backup::names::setting_name(&key).to_owned()
}

/// Why a restore did not set the setting `key` (its `why`), in plain words.
#[uniffi::export]
pub fn backup_not_set_why(key: String, why: String) -> String {
    szn_daemon::backup::names::not_set_why(&key, &why)
}

/// A system's name as people write it (a backup's `platform`).
#[uniffi::export]
pub fn backup_system_name(system: String) -> String {
    szn_daemon::backup::names::system_name(&system).to_owned()
}

/// The options of a restore, as the app gives them.
pub(crate) fn options(settings: bool, folders: bool, revoke_old: bool) -> RestoreOptions {
    RestoreOptions { settings, folders, revoke_old }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::fd::tests::{for_reading, for_writing};
    use crate::node::tests::{node, running};
    use crate::{NodeState, SznNode};

    fn root_of(tmp: &Path) -> SecretKey {
        key_of_file(&std::fs::read(tmp.join("root.key")).unwrap(), None).unwrap()
    }

    fn start(n: &SznNode) {
        n.start().unwrap();
        assert!(matches!(n.wait_running(60_000), NodeState::Running { .. }));
    }

    fn post(n: &SznNode, path: &str, body: serde_json::Value) -> serde_json::Value {
        let a = n.request("POST".into(), path.into(), Some(body.to_string()), 0).unwrap();
        assert_eq!(a.status, 200, "{path}: {}", String::from_utf8_lossy(&a.body));
        serde_json::from_slice(&a.body).unwrap()
    }

    #[test]
    fn sentences() {
        assert_eq!(sentence("this is not a Sazanami backup file"), "This is not a Sazanami backup file.");
        assert_eq!(sentence("done."), "Done.");
        assert_eq!(sentence(""), "");
    }

    /// A node with follows and prefs saves a backup to a descriptor; a new node of the same identity, set up from
    /// the root key file (held for the restore step), restores it.
    #[test]
    fn save_then_restore_on_a_new_install() {
        let tmp = tempfile::tempdir().unwrap();
        let a_dir = tmp.path().join("a");
        std::fs::create_dir_all(&a_dir).unwrap();
        let a = node(&a_dir);
        start(&a);
        let other = SecretKey::generate().unwrap();
        let other_text = key_to_text(&other.public(), KeyRole::Identity);
        post(&a, "/api/follow", serde_json::json!({ "key": other_text }));
        post(&a, "/api/backup/prefs", serde_json::json!({ "platform": "android", "prefs": { "theme": "Dark" } }));
        post(&a, "/api/backup/prefs", serde_json::json!({ "platform": "desktop", "prefs": { "theme": "Light" } }));
        let file = tmp.path().join("b.szbackup");
        let size = a.backup_save(for_writing(&file), true).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().len(), size);
        assert_eq!(a.stop(60_000), NodeState::Stopped);
        assert!(backup_file_name().starts_with("sazanami-backup-"));

        // Not a backup: refused at once.
        let junk = tmp.path().join("junk");
        std::fs::write(&junk, b"hello").unwrap();
        let e = a.backup_load(for_reading(&junk)).unwrap_err();
        assert!(matches!(&e, SznError::BadBackup(m) if m == "This is not a Sazanami backup file."), "{e:?}");

        // The new install: set up from the root key file, which stays held for the restore.
        let b_dir = tmp.path().join("b");
        let b = SznNode::new(b_dir.join("node").display().to_string());
        assert!(!b.backup_holds_root());
        b.restore_from_key_file(for_reading(&a_dir.join("root.key")), None, None).unwrap();
        assert!(b.backup_holds_root());
        std::fs::copy(a_dir.join("node/config.toml"), b_dir.join("node/config.toml")).unwrap();
        start(&b);
        // The new install's app sent its own preferences before the restore step.
        post(&b, "/api/backup/prefs", serde_json::json!({ "platform": "android", "prefs": { "theme": "System" } }));
        let head = b.backup_load_path(file.display().to_string()).unwrap();
        assert_eq!(head.identity, running(&b, "/api/status")["identity"].as_str().unwrap());
        assert_eq!(head.size, size);
        let c = b.backup_open_held().unwrap();
        assert_eq!(c.follows, 1);
        assert_eq!(c.platform, std::env::consts::OS);
        assert!(!c.blobs_left_out);
        let report: serde_json::Value = serde_json::from_str(&b.backup_restore(true, true, false).unwrap()).unwrap();
        assert_eq!(report["follows"]["added"], 1, "{report}");
        assert_eq!(report["prefs"]["android"]["theme"], "Dark", "{report}");
        assert!(report.get("revoked").is_none(), "{report}");
        // Done: nothing held any more.
        assert!(!b.backup_holds_root());
        assert!(matches!(b.backup_restore(false, false, false), Err(SznError::Failed(_))));
        let follows = running(&b, "/api/follows");
        assert!(follows.to_string().contains(&other_text), "{follows}");
        // The other system's preferences are kept for the next backups; this one's stay the app's own.
        let again = tmp.path().join("again.szbackup");
        b.backup_save(for_writing(&again), true).unwrap();
        b.backup_load_path(again.display().to_string()).unwrap();
        b.backup_open_key_file(for_reading(&a_dir.join("root.key")), None).unwrap();
        let report: serde_json::Value = serde_json::from_str(&b.backup_restore(false, false, false).unwrap()).unwrap();
        assert_eq!(report["prefs"]["desktop"]["theme"], "Light", "{report}");
        assert_eq!(report["prefs"]["android"]["theme"], "System", "{report}");
        assert_eq!(b.stop(60_000), NodeState::Stopped);
    }

    /// With the download folder in the app's storage (the data folder's `downloads`, as the app has it until the
    /// user picks one), a group can be founded, and a restore on a new install gives it its folder back there.
    #[test]
    fn group_folder_in_app_storage() {
        let in_app = |dir: &Path| {
            let config = dir.join("node/config.toml");
            let text = std::fs::read_to_string(&config).unwrap();
            let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with("download_dir")).collect();
            std::fs::write(&config, kept.join("\n")).unwrap();
        };
        let tmp = tempfile::tempdir().unwrap();
        // The node reports canonical paths (macOS's temp folder is behind a symlink).
        let root = szn_sys::path::canonical(tmp.path()).unwrap();
        let a_dir = root.join("a");
        std::fs::create_dir_all(&a_dir).unwrap();
        let a = node(&a_dir);
        in_app(&a_dir);
        start(&a);
        let g = post(&a, "/api/groups", serde_json::json!({ "name": "Band" }));
        let folder = g["folder"].as_str().unwrap_or_else(|| panic!("{g}")).to_owned();
        assert!(folder.starts_with(&a_dir.join("node/downloads").display().to_string()), "{g}");
        let file = root.join("g.szbackup");
        a.backup_save(for_writing(&file), true).unwrap();
        assert_eq!(a.stop(60_000), NodeState::Stopped);
        // The old install's folders are gone, as on a new phone.
        std::fs::remove_dir_all(a_dir.join("node/downloads")).unwrap();

        let b_dir = root.join("b");
        let b = SznNode::new(b_dir.join("node").display().to_string());
        b.restore_from_key_file(for_reading(&a_dir.join("root.key")), None, None).unwrap();
        std::fs::copy(a_dir.join("node/config.toml"), b_dir.join("node/config.toml")).unwrap();
        start(&b);
        b.backup_load_path(file.display().to_string()).unwrap();
        b.backup_open_held().unwrap();
        let report: serde_json::Value = serde_json::from_str(&b.backup_restore(false, false, false).unwrap()).unwrap();
        let back = report["groups"][0]["folder"].as_str().unwrap_or_else(|| panic!("{report}"));
        assert!(back.starts_with(&b_dir.join("node/downloads").display().to_string()), "{report}");
        assert_eq!(report["groups"][0]["added"], true, "{report}");
        assert_eq!(b.stop(60_000), NodeState::Stopped);
    }

    /// Settings › Restore: the file, then the words; another identity's file is refused before any key is asked,
    /// naming whose it is; revoking the old install signs a revocation of its device key.
    #[test]
    fn restore_into_the_running_node_with_words() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        start(&n);
        let file = tmp.path().join("b.szbackup");
        n.backup_save(for_writing(&file), false).unwrap();

        // Another identity's backup.
        let o_dir = tmp.path().join("other");
        std::fs::create_dir_all(&o_dir).unwrap();
        let o = node(&o_dir);
        start(&o);
        let o_file = tmp.path().join("o.szbackup");
        o.backup_save(for_writing(&o_file), true).unwrap();
        let o_id = running(&o, "/api/status")["identity"].as_str().unwrap().to_owned();
        assert_eq!(o.stop(60_000), NodeState::Stopped);
        let e = n.backup_load(for_reading(&o_file)).unwrap_err();
        assert!(
            matches!(&e, SznError::BadBackup(m) if m.contains(&o_id) && m.starts_with("This backup is for the identity")),
            "{e:?}"
        );

        // This node's own backup, opened with the words: wrong words first.
        n.backup_load(for_reading(&file)).unwrap();
        assert!(matches!(n.backup_open_words("tide pool".into()), Err(SznError::BadWords(_))));
        let words = szn_model::phrase::to_words(&root_of(tmp.path()).seed());
        let c = n.backup_open_words(words).unwrap();
        assert_eq!(c.follows, 0);
        // The backup was made by this very install: revoking "the old install" leaves this node's key alone.
        let report: serde_json::Value = serde_json::from_str(&n.backup_restore(false, false, true).unwrap()).unwrap();
        assert_eq!(report["revoked"], serde_json::json!([]), "{report}");
        assert!(report["settings"].is_null(), "{report}");
        assert_eq!(n.stop(60_000), NodeState::Stopped);
    }

    /// The root key file of another identity does not open the file; dropping the restore wipes what is held.
    #[test]
    fn key_file_of_another_identity_and_forget() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        start(&n);
        let file = tmp.path().join("b.szbackup");
        n.backup_save(for_writing(&file), true).unwrap();
        let other = tmp.path().join("other.key");
        std::fs::write(&other, szn_daemon::keys::root_file_bytes(&SecretKey::generate().unwrap(), None).unwrap())
            .unwrap();
        n.backup_load(for_reading(&file)).unwrap();
        let e = n.backup_open_key_file(for_reading(&other), None).unwrap_err();
        assert!(matches!(&e, SznError::BadBackup(m) if m.starts_with("This backup is for the identity")), "{e:?}");
        assert!(!n.backup_holds_root());
        let c = n.backup_open_key_file(for_reading(&tmp.path().join("root.key")), None).unwrap();
        assert_eq!(c.groups, 0);
        assert!(n.backup_holds_root());
        n.backup_forget();
        assert!(!n.backup_holds_root());
        assert!(matches!(n.backup_restore(false, false, false), Err(SznError::Failed(_))));
        assert_eq!(n.stop(60_000), NodeState::Stopped);
    }

    /// The node keeps the copy for Android's backup in the file it is given, and says so in `GET /api/backup`.
    #[test]
    fn system_backup_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        let sys = tmp.path().join("files/backup/sazanami.szbackup");
        std::fs::create_dir_all(sys.parent().unwrap()).unwrap();
        n.set_system_backup(Some(sys.display().to_string()));
        start(&n);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !sys.exists() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(sys.exists());
        let st = running(&n, "/api/backup");
        assert_eq!(st["system"]["path"], sys.display().to_string(), "{st}");
        assert_eq!(st["system"]["max"], 25_000_000, "{st}");
        // The copy is this identity's backup.
        let head = n.backup_load_path(sys.display().to_string()).unwrap();
        assert_eq!(head.identity, running(&n, "/api/status")["identity"].as_str().unwrap());
        n.backup_forget();
        assert_eq!(n.stop(60_000), NodeState::Stopped);
    }
}
