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
        fn grab_window(path: &QString) -> bool;
        #[namespace = "szn"]
        fn setup();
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

use crate::conn::State;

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

    fn grab(&self, path: &QString) -> bool {
        qobject::grab_window(path)
    }

    fn control_reply(self: Pin<&mut Self>, text: &QString) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", text.to_string().replace('\n', " "));
        let _ = out.flush();
    }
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
