//! The bridge between QML and the daemon: requests run on worker threads and their answers come back to the GUI
//! thread as signals, so the GUI never waits on the network.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    unsafe extern "C++" {
        include!("szn-app/cpp/helpers.h");
        #[namespace = "szn"]
        #[cxx_name = "grabWindow"]
        fn grab_window(path: &QString, name: &QString) -> bool;
        #[namespace = "szn"]
        fn setup(settings_dir: &QString);
        #[namespace = "szn"]
        #[cxx_name = "quitOnLastWindow"]
        fn quit_on_last_window(on: bool);
        #[namespace = "szn"]
        #[cxx_name = "localPath"]
        fn local_path(url: &QString) -> QString;
        #[namespace = "szn"]
        #[cxx_name = "fileUrl"]
        fn file_url(path: &QString) -> QString;
        #[namespace = "szn"]
        #[cxx_name = "openFolder"]
        fn open_folder(path: &QString) -> bool;
        #[namespace = "szn"]
        #[cxx_name = "copyText"]
        fn copy_text(text: &QString);
        #[namespace = "szn"]
        #[cxx_name = "clipboardText"]
        fn clipboard_text() -> QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, state)]
        #[qproperty(QString, problem)]
        #[qproperty(QString, data_dir, cxx_name = "dataDir")]
        #[qproperty(bool, started_here, cxx_name = "startedHere")]
        #[qproperty(bool, control)]
        type Backend = super::BackendRust;

        /// Sends a request: `body` empty for a `GET`, JSON text for a `POST`. The answer comes as `reply(id, …)`.
        #[qinvokable]
        fn request(self: Pin<&mut Backend>, id: i32, path: &QString, body: &QString);

        /// Connects to the local node's daemon, starting it when it does not run.
        #[qinvokable]
        #[cxx_name = "connectLocal"]
        fn connect_local(self: Pin<&mut Backend>);

        /// Starts `szn daemon` on the local data folder.
        #[qinvokable]
        #[cxx_name = "startDaemon"]
        fn start_daemon(self: Pin<&mut Backend>);

        /// Makes the node (`identity` false: `szn init`) or another identity of the running node (`szn identity`):
        /// `source` is `new`, `words` or `file`. The answer comes as `made`.
        #[qinvokable]
        #[cxx_name = "makeIdentity"]
        fn make_identity(
            self: Pin<&mut Backend>,
            identity: bool,
            source: &QString,
            file: &QString,
            passphrase: &QString,
            words: &QString,
        );

        /// Makes the node from an existing identity (`source` `words` or `file`, as `makeIdentity`) and restores a
        /// backup file into it (`szn init … --backup`), revoking the install that made it with `revoke_old`. The
        /// answer comes as `made`.
        #[qinvokable]
        #[cxx_name = "makeFromBackup"]
        fn make_from_backup(
            self: Pin<&mut Backend>,
            source: &QString,
            file: &QString,
            passphrase: &QString,
            words: &QString,
            backup: &QString,
            revoke_old: bool,
        );

        /// Restores a backup file into the running node (`szn backup restore`) with the root key from its words
        /// (`source` `words`) or its file (`file`, with its passphrase). `what` holds the check boxes: 1 the
        /// settings, 2 the library folders, 4 revoke the old install. The answer comes as `backupRestored`.
        #[qinvokable]
        #[cxx_name = "restoreBackup"]
        fn restore_backup(
            self: Pin<&mut Backend>,
            backup: &QString,
            source: &QString,
            file: &QString,
            passphrase: &QString,
            words: &QString,
            what: i32,
        );

        /// Where "Save a backup…" offers to write: in `dir` (the automatic copies' folder; "" for the home folder),
        /// named as the daemon names its copies.
        #[qinvokable]
        #[cxx_name = "defaultBackupFile"]
        fn default_backup_file(self: &Backend, dir: &QString) -> QString;

        /// A setting's name on the Settings pages, for a restore's report (the Android app's names too).
        #[qinvokable]
        #[cxx_name = "settingName"]
        fn setting_name(self: &Backend, key: &QString) -> QString;

        /// Why a restore did not set the setting `key` (a `why` of its report), in plain words.
        #[qinvokable]
        #[cxx_name = "notSetWhy"]
        fn not_set_why(self: &Backend, key: &QString, why: &QString) -> QString;

        /// A system's name as people write it (`linux`: Linux), for the system a backup was made on.
        #[qinvokable]
        #[cxx_name = "systemName"]
        fn system_name(self: &Backend, system: &QString) -> QString;

        /// Revokes a device of an identity with its root key file (`szn device revoke`); the passphrase goes to
        /// `szn` in its environment. The answer comes as `revoked`.
        #[qinvokable]
        #[cxx_name = "revokeDevice"]
        fn revoke_device(self: Pin<&mut Backend>, device: &QString, file: &QString, passphrase: &QString);

        /// Where a new root key file goes by default.
        #[qinvokable]
        #[cxx_name = "defaultRootFile"]
        fn default_root_file(self: &Backend) -> QString;

        /// The root key file offered first for a revoke: the first default name that is a file ("" when none is).
        #[qinvokable]
        #[cxx_name = "foundRootFile"]
        fn found_root_file(self: &Backend) -> QString;

        /// Whether a root key file has a passphrase.
        #[qinvokable]
        #[cxx_name = "rootFileLocked"]
        fn root_file_locked(self: &Backend, file: &QString) -> bool;

        /// What happens to the local node when the app ends: `stop-started` (the daemon this app started stops),
        /// `leave` (it keeps running) or `stop` (the local daemon stops, whoever started it).
        #[qinvokable]
        #[cxx_name = "onExit"]
        fn on_exit(self: &Backend, what: &QString);

        /// Whether closing the last window ends the app (false while it lives on in the tray).
        #[qinvokable]
        #[cxx_name = "quitOnClose"]
        fn quit_on_close(self: &Backend, on: bool);

        /// The local path of a file URL (a dropped folder), "" for another URL.
        #[qinvokable]
        #[cxx_name = "localPath"]
        fn path_of_url(self: &Backend, url: &QString) -> QString;

        /// The file URL of a local path.
        #[qinvokable]
        #[cxx_name = "fileUrl"]
        fn url_of_path(self: &Backend, path: &QString) -> QString;

        /// Shows a local folder (a release's) in the file manager.
        #[qinvokable]
        #[cxx_name = "openFolder"]
        fn show_folder(self: &Backend, path: &QString) -> bool;

        /// Puts text on the clipboard (a record ID, a follow link).
        #[qinvokable]
        fn copy(self: &Backend, text: &QString);

        /// The clipboard's text (tests).
        #[qinvokable]
        fn clipboard(self: &Backend) -> QString;

        /// The file URL of the folder holding a local path, for a file dialog ("" when it has none).
        #[qinvokable]
        #[cxx_name = "folderUrl"]
        fn folder_url(self: &Backend, path: &QString) -> QString;

        /// macOS: links the app's `szn` onto the `PATH` (`/usr/local/bin`), asking for an administrator's password.
        /// The answer comes as `toolInstalled`.
        #[qinvokable]
        #[cxx_name = "installCommandLineTool"]
        fn install_command_line_tool(self: Pin<&mut Backend>);

        /// Answers a control command (test mode).
        #[qinvokable]
        #[cxx_name = "controlReply"]
        fn control_reply(self: Pin<&mut Backend>, text: &QString);

        /// Saves a PNG of a window, popups included (test mode): the one named `name` (its objectName), else the
        /// main one.
        #[qinvokable]
        fn grab(self: &Backend, path: &QString, name: &QString) -> bool;

        /// The answer to `request`: the HTTP status (0: the node did not answer) and the JSON body.
        #[qsignal]
        fn reply(self: Pin<&mut Backend>, id: i32, status: i32, body: QString);

        /// The answer to `makeIdentity`: the identity made (empty on failure, with the error), its root key file,
        /// for a new identity its recovery words, and with a backup what its restore did (JSON text).
        #[qsignal]
        fn made(
            self: Pin<&mut Backend>,
            error: QString,
            key: QString,
            file: QString,
            words: QString,
            restored: QString,
        );

        /// The answer to `restoreBackup`: the error ("" when restored) and what the restore did (JSON text).
        #[qsignal]
        #[cxx_name = "backupRestored"]
        fn backup_restored(self: Pin<&mut Backend>, error: QString, report: QString);

        /// The answer to `revokeDevice`: the error, "" when the device is revoked.
        #[qsignal]
        fn revoked(self: Pin<&mut Backend>, error: QString);

        /// The answer to `installCommandLineTool`: an error or what was done (both empty: the user cancelled).
        #[qsignal]
        #[cxx_name = "toolInstalled"]
        fn tool_installed(self: Pin<&mut Backend>, error: QString, message: QString);

        /// A control command (test mode): JSON text.
        #[qsignal]
        #[cxx_name = "controlCommand"]
        fn control_command(self: Pin<&mut Backend>, text: QString);
    }

    impl cxx_qt::Threading for Backend {}
    impl cxx_qt::Initialize for Backend {}
}

use std::io::Write as _;
use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;

use crate::conn::{OnExit, State};
use crate::setup::{self, Secret};

/// The Rust side of `Backend`.
#[derive(Default)]
pub struct BackendRust {
    state: QString,
    problem: QString,
    data_dir: QString,
    started_here: bool,
    control: bool,
}

impl qobject::Backend {
    fn request(self: Pin<&mut Self>, id: i32, path: &QString, body: &QString) {
        let thread = self.qt_thread();
        let (path, body) = (path.to_string(), body.to_string());
        let lane = path.clone();
        crate::pool::request(&lane, move || {
            let conn = crate::conn();
            let a = conn.request(&path, if body.is_empty() { None } else { Some(&body) });
            let text = a.body.to_string();
            let status = i32::from(a.status);
            let _ = thread.queue(move |b| b.reply(id, status, QString::from(&text)));
        });
    }

    fn connect_local(mut self: Pin<&mut Self>) {
        self.as_mut().set_state(QString::from("unknown"));
        let thread = self.qt_thread();
        crate::pool::run(move || {
            let s = crate::conn().connect_local();
            let _ = thread.queue(move |b| if s == State::NotRunning { b.start_daemon() } else { apply(b, s) });
        });
    }

    fn start_daemon(mut self: Pin<&mut Self>) {
        self.as_mut().set_state(QString::from("starting"));
        let thread = self.qt_thread();
        std::thread::spawn(move || {
            let s = match crate::conn().start_daemon() {
                Ok(()) => State::Connected,
                Err(e) => State::Failed(format!("{e:#}")),
            };
            let _ = thread.queue(move |b| apply(b, s));
        });
    }

    fn make_identity(
        self: Pin<&mut Self>,
        identity: bool,
        source: &QString,
        file: &QString,
        passphrase: &QString,
        words: &QString,
    ) {
        let req = |source| setup::Request {
            identity,
            source,
            file: std::path::PathBuf::from(file.to_string()),
            passphrase: Secret::new(passphrase.to_string()),
            words: Secret::new(words.to_string()),
            backup: None,
            revoke_old: false,
        };
        let r = setup::Source::parse(&source.to_string()).map(req);
        make(self, r);
    }

    fn make_from_backup(
        self: Pin<&mut Self>,
        source: &QString,
        file: &QString,
        passphrase: &QString,
        words: &QString,
        backup: &QString,
        revoke_old: bool,
    ) {
        let req = |source| setup::Request {
            identity: false,
            source,
            file: std::path::PathBuf::from(file.to_string()),
            passphrase: Secret::new(passphrase.to_string()),
            words: Secret::new(words.to_string()),
            backup: Some(std::path::PathBuf::from(backup.to_string())),
            revoke_old,
        };
        let r = setup::Source::parse(&source.to_string()).map(req);
        make(self, r);
    }

    fn restore_backup(
        self: Pin<&mut Self>,
        backup: &QString,
        source: &QString,
        file: &QString,
        passphrase: &QString,
        words: &QString,
        what: i32,
    ) {
        let thread = self.qt_thread();
        let req = |source| setup::Restore {
            backup: std::path::PathBuf::from(backup.to_string()),
            source,
            file: std::path::PathBuf::from(file.to_string()),
            passphrase: Secret::new(passphrase.to_string()),
            words: Secret::new(words.to_string()),
            settings: what & 1 != 0,
            folders: what & 2 != 0,
            revoke_old: what & 4 != 0,
        };
        let r = setup::Source::parse(&source.to_string()).map(req);
        std::thread::spawn(move || {
            let (error, report) = match r.and_then(|req| setup::restore(&crate::conn().local, req)) {
                Ok(report) => (String::new(), report),
                Err(e) => (format!("{e:#}"), String::new()),
            };
            let _ = thread.queue(move |b| b.backup_restored(QString::from(&error), QString::from(&report)));
        });
    }

    fn default_backup_file(&self, dir: &QString) -> QString {
        QString::from(&setup::default_backup_file(&dir.to_string()).display().to_string())
    }

    fn setting_name(&self, key: &QString) -> QString {
        QString::from(szn_daemon::backup::names::setting_name(&key.to_string()))
    }

    fn not_set_why(&self, key: &QString, why: &QString) -> QString {
        QString::from(&szn_daemon::backup::names::not_set_why(&key.to_string(), &why.to_string()))
    }

    fn system_name(&self, system: &QString) -> QString {
        QString::from(szn_daemon::backup::names::system_name(&system.to_string()))
    }

    fn revoke_device(self: Pin<&mut Self>, device: &QString, file: &QString, passphrase: &QString) {
        let thread = self.qt_thread();
        let device = device.to_string();
        let file = std::path::PathBuf::from(file.to_string());
        let passphrase = Secret::new(passphrase.to_string());
        std::thread::spawn(move || {
            let r = setup::revoke(&crate::conn().local, &device, &file, passphrase);
            let error = match r {
                Ok(_) => String::new(),
                Err(e) => format!("{e:#}"),
            };
            let _ = thread.queue(move |b| b.revoked(QString::from(&error)));
        });
    }

    fn default_root_file(&self) -> QString {
        QString::from(&setup::default_root_file().display().to_string())
    }

    fn found_root_file(&self) -> QString {
        QString::from(&setup::found_root_file().map(|p| p.display().to_string()).unwrap_or_default())
    }

    fn root_file_locked(&self, file: &QString) -> bool {
        setup::locked(std::path::Path::new(&file.to_string()))
    }

    fn on_exit(&self, what: &QString) {
        let e = match what.to_string().as_str() {
            "leave" => OnExit::Leave,
            "stop" => OnExit::StopAny,
            _ => OnExit::StopStarted,
        };
        crate::conn().set_on_exit(e);
    }

    fn quit_on_close(&self, on: bool) {
        qobject::quit_on_last_window(on);
    }

    fn grab(&self, path: &QString, name: &QString) -> bool {
        qobject::grab_window(path, name)
    }

    fn path_of_url(&self, url: &QString) -> QString {
        qobject::local_path(url)
    }

    fn url_of_path(&self, path: &QString) -> QString {
        qobject::file_url(path)
    }

    fn folder_url(&self, path: &QString) -> QString {
        let p = path.to_string();
        match std::path::Path::new(&p).parent().filter(|d| !d.as_os_str().is_empty()) {
            Some(d) => qobject::file_url(&QString::from(&d.display().to_string())),
            None => QString::default(),
        }
    }

    fn show_folder(&self, path: &QString) -> bool {
        qobject::open_folder(path)
    }

    fn copy(&self, text: &QString) {
        qobject::copy_text(text);
    }

    fn clipboard(&self) -> QString {
        qobject::clipboard_text()
    }

    fn install_command_line_tool(self: Pin<&mut Self>) {
        let thread = self.qt_thread();
        std::thread::spawn(move || {
            let (error, message) = match crate::cli_tool::install() {
                Ok(m) => (String::new(), m.unwrap_or_default()),
                Err(e) => (format!("{e:#}"), String::new()),
            };
            let _ = thread.queue(move |b| b.tool_installed(QString::from(&error), QString::from(&message)));
        });
    }

    fn control_reply(self: Pin<&mut Self>, text: &QString) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", text.to_string().replace('\n', " "));
        let _ = out.flush();
    }
}

/// Runs `szn` for a setup request on a worker thread; the answer comes as `made`. The words and the passphrase are
/// wiped once used.
fn make(b: Pin<&mut qobject::Backend>, r: anyhow::Result<setup::Request>) {
    let thread = b.qt_thread();
    std::thread::spawn(move || {
        let r = r.and_then(|req| setup::make(&crate::conn().local, req));
        let _ = thread.queue(move |b| match r {
            Ok(m) => {
                let words = QString::from(m.words.as_str());
                drop(m.words);
                let (key, file, restored) =
                    (QString::from(&m.key), QString::from(&m.root_key_file), QString::from(&m.restored));
                b.made(QString::default(), key, file, words, restored)
            }
            Err(e) => b.made(
                QString::from(&format!("{e:#}")),
                QString::default(),
                QString::default(),
                QString::default(),
                QString::default(),
            ),
        });
    });
}

/// Publishes a connection state to QML.
fn apply(mut b: Pin<&mut qobject::Backend>, s: State) {
    let conn = crate::conn();
    let problem = if let State::Failed(m) = &s { m.clone() } else { String::new() };
    b.as_mut().set_problem(QString::from(&problem));
    b.as_mut().set_started_here(conn.started_here());
    b.as_mut().set_state(QString::from(s.name()));
}

impl cxx_qt::Initialize for qobject::Backend {
    fn initialize(mut self: Pin<&mut Self>) {
        let conn = crate::conn();
        self.as_mut().set_data_dir(QString::from(&conn.local.data_dir.display().to_string()));
        self.as_mut().set_state(QString::from("unknown"));
        let control = crate::control_enabled();
        self.as_mut().set_control(control);
        if control {
            // Commands come one per line on stdin; answers go one per line to stdout.
            let thread = self.qt_thread();
            std::thread::spawn(move || {
                let stdin = std::io::stdin();
                let mut line = String::new();
                loop {
                    line.clear();
                    match stdin.read_line(&mut line) {
                        Ok(0) | Err(_) => {
                            let _ = thread.queue(|b| b.control_command(QString::from("{\"cmd\":\"quit\"}")));
                            return;
                        }
                        Ok(_) => {
                            let text = line.trim().to_owned();
                            if !text.is_empty() {
                                let _ = thread.queue(move |b| b.control_command(QString::from(&text)));
                            }
                        }
                    }
                }
            });
        }
        let _ = self.rust();
    }
}
