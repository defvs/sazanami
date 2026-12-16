//! The terminal: hidden input (passphrases) and colours.

#![allow(clippy::disallowed_methods, reason = "the terminal device")]

use std::io::{self, IsTerminal};

/// Asks for a line at the terminal without showing what is typed (a passphrase), also when standard input and
/// output are redirected. Fails with `NotFound` when the process has no terminal.
pub fn read_hidden(prompt: &str) -> io::Result<String> {
    let none = |e: io::Error| io::Error::new(io::ErrorKind::NotFound, e);
    #[cfg(unix)]
    {
        use std::io::{BufRead, Write};
        let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").map_err(none)?;
        let stty = |arg: &str| std::process::Command::new("stty").arg(arg).stdin(tty.try_clone()?).status();
        let mut w = tty.try_clone()?;
        write!(w, "{prompt}")?;
        w.flush()?;
        let _ = stty("-echo");
        let mut line = String::new();
        let r = io::BufReader::new(tty.try_clone()?).read_line(&mut line);
        let _ = stty("echo");
        writeln!(w)?;
        r?;
        Ok(line.trim_end_matches(['\n', '\r']).to_owned())
    }
    #[cfg(windows)]
    {
        let input = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$").map_err(none)?;
        let output = std::fs::OpenOptions::new().write(true).open("CONOUT$").map_err(none)?;
        crate::windows::write_console(&output, prompt)?;
        crate::windows::set_echo(&input, false)?;
        let r = crate::windows::read_console_line(&input);
        let _ = crate::windows::set_echo(&input, true);
        crate::windows::write_console(&output, "\r\n")?;
        r
    }
}

/// Lets a program without a console of its own (the Windows desktop app) print to the console it was started from,
/// if any (its usage and errors). Does nothing elsewhere.
pub fn attach_parent_console() {
    #[cfg(windows)]
    crate::windows::attach_parent_console();
}

/// Whether standard output is a terminal that shows ANSI colours (on Windows, after turning them on).
pub fn stdout_colours() -> bool {
    colours(&io::stdout())
}

/// Whether standard error is a terminal that shows ANSI colours (on Windows, after turning them on).
pub fn stderr_colours() -> bool {
    colours(&io::stderr())
}

#[cfg(unix)]
fn colours(s: &impl IsTerminal) -> bool {
    s.is_terminal()
}

#[cfg(windows)]
fn colours(s: &(impl IsTerminal + std::os::windows::io::AsRawHandle)) -> bool {
    s.is_terminal() && crate::windows::enable_ansi(s)
}
