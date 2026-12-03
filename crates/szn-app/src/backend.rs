//! The bridge between QML and the daemon: requests run on worker threads and their answers come back to the GUI
//! thread as signals, so the GUI never waits on the network.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
    }

    unsafe extern "C++" {
        include!("szn-app/cpp/helpers.h");
        #[namespace = "szn"]
        #[cxx_name = "grabWindow"]
        fn grab_window(path: &QString) -> bool;
        #[namespace = "szn"]
        fn setup(settings_dir: &QString);
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, state)]
        #[qproperty(QString, problem)]
        #[qproperty(QString, data_dir, cxx_name = "dataDir")]
        #[qproperty(QString, remote)]
        #[qproperty(bool, started_here, cxx_name = "startedHere")]
        #[qproperty(bool, control)]
        type Backend = super::BackendRust;

        /// Sends a request: `body` empty for a `GET`, JSON text for a `POST`. The answer comes as `reply(id, …)`.
        #[qinvokable]
        fn request(self: Pin<&mut Backend>, id: i32, path: &QString, body: &QString);

        /// Connects to the local node's daemon (if one runs).
        #[qinvokable]
        #[cxx_name = "connectLocal"]
        fn connect_local(self: Pin<&mut Backend>);

        /// Starts `szn daemon` on the local data folder.
        #[qinvokable]
        #[cxx_name = "startDaemon"]
        fn start_daemon(self: Pin<&mut Backend>);

        /// Connects through a `szn ui` login link.
        #[qinvokable]
        #[cxx_name = "connectLink"]
        fn connect_link(self: Pin<&mut Backend>, link: &QString);

        /// Leaves the node reached through a login link, and looks at the local one again.
        #[qinvokable]
        fn disconnect(self: Pin<&mut Backend>);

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

        /// Where a new root key file goes by default.
        #[qinvokable]
        #[cxx_name = "defaultRootFile"]
        fn default_root_file(self: &Backend) -> QString;

        /// Whether a root key file has a passphrase.
        #[qinvokable]
        #[cxx_name = "rootFileLocked"]
        fn root_file_locked(self: &Backend, file: &QString) -> bool;

        /// The local path of a file dialog's URL, with the system's separators (empty for another URL).
        #[qinvokable]
        #[cxx_name = "localPath"]
        fn local_path(self: &Backend, url: &QUrl) -> QString;

        /// The URL of a local path, for a file dialog (empty for an empty path).
        #[qinvokable]
        #[cxx_name = "fileUrl"]
        fn file_url(self: &Backend, path: &QString) -> QUrl;

        /// The URL of the folder holding a local path, for a file dialog (empty when it has none).
        #[qinvokable]
        #[cxx_name = "folderUrl"]
        fn folder_url(self: &Backend, path: &QString) -> QUrl;

        /// macOS: links the app's `szn` onto the `PATH` (`/usr/local/bin`), asking for an administrator's password.
        /// The answer comes as `toolInstalled`.
        #[qinvokable]
        #[cxx_name = "installCommandLineTool"]
        fn install_command_line_tool(self: Pin<&mut Backend>);

        /// Answers a control command (test mode).
        #[qinvokable]
        #[cxx_name = "controlReply"]
        fn control_reply(self: Pin<&mut Backend>, text: &QString);

        /// Saves a PNG of the window, popups included (test mode).
        #[qinvokable]
        fn grab(self: &Backend, path: &QString) -> bool;

        /// The answer to `request`: the HTTP status (0: the node did not answer) and the JSON body.
        #[qsignal]
        fn reply(self: Pin<&mut Backend>, id: i32, status: i32, body: QString);

        /// The answer to `makeIdentity`: the identity made (empty on failure, with the error), its root key file and,
        /// for a new identity, its recovery words.
        #[qsignal]
        fn made(self: Pin<&mut Backend>, error: QString, key: QString, file: QString, words: QString);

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
use cxx_qt_lib::{QString, QUrl};

use crate::conn::State;
use crate::setup::{self, Secret};

/// The Rust side of `Backend`.
#[derive(Default)]
pub struct BackendRust {
    state: QString,
    problem: QString,
    data_dir: QString,
    remote: QString,
    started_here: bool,
    control: bool,
}

impl qobject::Backend {
    fn request(self: Pin<&mut Self>, id: i32, path: &QString, body: &QString) {
        let thread = self.qt_thread();
        let (path, body) = (path.to_string(), body.to_string());
        crate::pool::run(move || {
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
            let _ = thread.queue(move |b| apply(b, s));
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

    fn connect_link(mut self: Pin<&mut Self>, link: &QString) {
        self.as_mut().set_state(QString::from("unknown"));
        let thread = self.qt_thread();
        let link = link.to_string();
        crate::pool::run(move || {
            let s = match crate::conn().connect_link(&link) {
                Ok(()) => State::Connected,
                Err(e) => State::Failed(format!("{e:#}")),
            };
            let _ = thread.queue(move |b| apply(b, s));
        });
    }

    fn disconnect(self: Pin<&mut Self>) {
        crate::conn().disconnect();
        self.connect_local();
    }

    fn make_identity(
        self: Pin<&mut Self>,
        identity: bool,
        source: &QString,
        file: &QString,
        passphrase: &QString,
        words: &QString,
    ) {
        let thread = self.qt_thread();
        let source = source.to_string();
        let file = std::path::PathBuf::from(file.to_string());
        let passphrase = Secret::new(passphrase.to_string());
        let words = Secret::new(words.to_string());
        std::thread::spawn(move || {
            let r = setup::Source::parse(&source).and_then(|source| {
                setup::make(&crate::conn().local, setup::Request { identity, source, file, passphrase, words })
            });
            let _ = thread.queue(move |b| match r {
                Ok(m) => {
                    let words = QString::from(m.words.as_str());
                    drop(m.words);
                    b.made(QString::default(), QString::from(&m.key), QString::from(&m.root_key_file), words)
                }
                Err(e) => {
                    b.made(QString::from(&format!("{e:#}")), QString::default(), QString::default(), QString::default())
                }
            });
        });
    }

    fn default_root_file(&self) -> QString {
        QString::from(&setup::default_root_file().display().to_string())
    }

    fn root_file_locked(&self, file: &QString) -> bool {
        setup::locked(std::path::Path::new(&file.to_string()))
    }

    fn local_path(&self, url: &QUrl) -> QString {
        url.to_local_file().map(|p| QString::from(&native_separators(&p.to_string()))).unwrap_or_default()
    }

    fn file_url(&self, path: &QString) -> QUrl {
        if path.is_empty() { QUrl::default() } else { QUrl::from_local_file(path) }
    }

    fn folder_url(&self, path: &QString) -> QUrl {
        let p = path.to_string();
        match std::path::Path::new(&p).parent().filter(|d| !d.as_os_str().is_empty()) {
            Some(d) => QUrl::from_local_file(&QString::from(&d.display().to_string())),
            None => QUrl::default(),
        }
    }

    fn grab(&self, path: &QString) -> bool {
        qobject::grab_window(path)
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

/// A path from Qt (always `/` separators) with the system's: `\\` on Windows.
fn native_separators(p: &str) -> String {
    if cfg!(windows) { p.replace('/', "\\") } else { p.to_owned() }
}

/// Publishes a connection state to QML.
fn apply(mut b: Pin<&mut qobject::Backend>, s: State) {
    let conn = crate::conn();
    let problem = if let State::Failed(m) = &s { m.clone() } else { String::new() };
    b.as_mut().set_problem(QString::from(&problem));
    b.as_mut().set_remote(QString::from(&conn.remote().unwrap_or_default()));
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
