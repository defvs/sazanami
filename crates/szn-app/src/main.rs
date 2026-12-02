//! `sazanami`: the native desktop app, a client of the daemon's local API.

// The code cxx-qt generates for the bridges is unsafe (FFI); the code written here is not.
#[allow(unsafe_code)]
mod backend;
mod conn;
#[allow(unsafe_code)]
mod images;
mod pool;
#[cfg(test)]
mod qml_check;

use std::path::PathBuf;
use std::sync::OnceLock;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QQuickStyle, QString, QUrl};

static CONN: OnceLock<conn::Conn> = OnceLock::new();
static CONTROL: OnceLock<bool> = OnceLock::new();

/// The connection.
pub fn conn() -> &'static conn::Conn {
    CONN.get().expect("the connection is set up first")
}

/// Whether the app takes control commands on stdin (tests).
pub fn control_enabled() -> bool {
    CONTROL.get().copied().unwrap_or(false)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut data: Option<PathBuf> = std::env::var_os("SZN_DATA_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut control = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--data-dir" => data = args.next().map(PathBuf::from),
            "--control" => control = true,
            _ => {}
        }
    }
    let given = data.is_some();
    let data_dir = data.or_else(szn_daemon::config::default_data_dir).unwrap_or_default();
    let _ = CONN.set(conn::Conn::new(conn::Local { data_dir, given, config: None }));
    let _ = CONTROL.set(control);

    let mut app = QGuiApplication::new();
    backend::qobject::setup();
    QQuickStyle::set_style(&QString::from("Fusion"));
    let mut engine = QQmlApplicationEngine::new();
    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/net/sazanami/app/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        app.exec();
    }
    conn().stop_started();
}
