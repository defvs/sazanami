//! `sazanami`: the native desktop app, a client of the daemon's local API.

#![allow(clippy::disallowed_methods, reason = "never runs on a phone: plain files on the host")]
// On Windows, a window program: no console window opens with it.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod audio;
// The code cxx-qt generates for the bridges is unsafe (FFI); the code written here is not.
#[allow(unsafe_code)]
mod audio_qml;
#[allow(unsafe_code)]
mod backend;
mod cli_tool;
mod conn;
#[allow(unsafe_code)]
mod images;
#[allow(unsafe_code)]
mod model;
mod pool;
#[cfg(test)]
mod qml_check;
#[allow(unsafe_code)]
mod rows;
mod setup;
#[allow(unsafe_code)]
mod transfers;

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

const USAGE: &str = "Usage: sazanami [--data-dir DIR] [--config FILE]

  --data-dir DIR  the node's data folder [env SZN_DATA_DIR; default: $XDG_DATA_HOME/sazanami; macOS:
                  ~/Library/Application Support/sazanami; Windows: %LOCALAPPDATA%\\sazanami; with a file named
                  `portable` beside the app: the `data` folder beside it]
  --config FILE   the settings file the daemon is started with [env SZN_CONFIG]
";

/// The options, as `szn` takes them (`--data-dir`, `--config`, their environment variables).
struct Opts {
    data: Option<PathBuf>,
    config: Option<PathBuf>,
    control: bool,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Opts, String> {
    let mut o = Opts { data: env_path("SZN_DATA_DIR"), config: env_path("SZN_CONFIG"), control: false };
    while let Some(a) = args.next() {
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_owned(), Some(v.to_owned())),
            _ => (a.clone(), None),
        };
        let mut value = |what: &str| -> Result<PathBuf, String> {
            let v = inline.clone().or_else(|| args.next()).filter(|v| !v.is_empty());
            v.map(PathBuf::from).ok_or_else(|| format!("{what} needs a value"))
        };
        match name.as_str() {
            "--data-dir" => o.data = Some(value("--data-dir")?),
            "--config" => o.config = Some(value("--config")?),
            "--control" => o.control = true,
            "-h" | "--help" => return Err(String::new()),
            _ => return Err(format!("unknown argument {a}")),
        }
    }
    Ok(o)
}

fn main() {
    let opts = match parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            szn_sys::term::attach_parent_console();
            print!("{USAGE}");
            return;
        }
        Err(e) => {
            szn_sys::term::attach_parent_console();
            eprint!("sazanami: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let given = opts.data.is_some();
    let data_dir = opts.data.or_else(szn_daemon::config::default_data_dir).unwrap_or_default();
    let _ = CONN.set(conn::Conn::new(conn::Local { data_dir, given, config: opts.config }));
    let _ = CONTROL.set(opts.control);

    let mut app = QGuiApplication::new();
    // A portable install keeps the app's own settings beside it too.
    let settings = szn_daemon::config::portable_dir().and_then(|_| szn_daemon::config::default_data_dir());
    let settings = settings.map(|d| d.join("app")).unwrap_or_default();
    backend::qobject::setup(&QString::from(&settings.display().to_string()));
    QQuickStyle::set_style(&QString::from("Fusion"));
    let mut engine = QQmlApplicationEngine::new();
    if let Some(mut engine) = engine.as_mut() {
        // A window that does not load ends the app, rather than leaving it running without one.
        engine
            .as_mut()
            .on_object_creation_failed(|_, url| {
                eprintln!("sazanami: {url} did not load");
                std::process::exit(1);
            })
            .release();
        engine.load(&QUrl::from("qrc:/qt/qml/net/sazanami/app/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        app.exec();
    }
    conn().exit();
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn p(a: &[&str]) -> Result<super::Opts, String> {
        parse(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn options_as_szn_takes_them() {
        let o = p(&["--data-dir", "/a", "--config=/b.toml", "--control"]).unwrap();
        assert_eq!(o.data.as_deref(), Some(std::path::Path::new("/a")));
        assert_eq!(o.config.as_deref(), Some(std::path::Path::new("/b.toml")));
        assert!(o.control);
        assert!(p(&["--data-dir=/x"]).unwrap().data.is_some());
        assert_eq!(p(&["--help"]).err().as_deref(), Some(""));
        assert!(p(&["--data-dir"]).is_err());
        assert!(p(&["stray"]).is_err());
        assert!(p(&["-platform", "offscreen"]).is_err());
    }
}
