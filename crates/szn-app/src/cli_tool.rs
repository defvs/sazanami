//! macOS: "Install Command Line Tool…" in the File menu links `szn`, which is inside the app bundle
//! (`Contents/MacOS/szn`), as `/usr/local/bin/szn`, on the `PATH` of every shell. Writing there takes an
//! administrator's password, asked for the standard way (an AppleScript `do shell script … with administrator
//! privileges`). The link follows the app as long as it stays where it is; moving the app breaks it, and running the
//! command again mends it.

use std::path::Path;

use anyhow::{Result, bail};

/// Where the link goes.
pub const LINK: &str = "/usr/local/bin/szn";

/// What happened: `None` when the user cancelled the password prompt.
pub fn install() -> Result<Option<String>> {
    let exe = std::env::current_exe()?;
    let szn = exe.with_file_name("szn");
    if !szn.is_file() {
        bail!("{} is missing", szn.display());
    }
    check_place(&szn)?;
    if std::fs::read_link(LINK).is_ok_and(|t| t == szn) {
        return Ok(Some(format!("{LINK} already runs the szn of this app.")));
    }
    run_privileged(&szn)
}

/// The app must run from where it stays: not from the disk image, nor from the read-only copy macOS runs an app
/// from when it was opened where it was downloaded (App Translocation).
fn check_place(szn: &Path) -> Result<()> {
    let s = szn.to_string_lossy();
    if s.starts_with("/Volumes/") || s.contains("/AppTranslocation/") {
        bail!(
            "Sazanami is running from {}, which goes away. Drag Sazanami into the Applications folder, open it from \
             there, then choose Install Command Line Tool again.",
            if s.starts_with("/Volumes/") { "its disk image" } else { "a temporary copy" }
        );
    }
    Ok(())
}

/// The AppleScript: the path comes as an argument (`item 1 of argv`), quoted by AppleScript for the shell, never
/// spliced into the script.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn script() -> Vec<&'static str> {
    vec![
        "on run argv",
        "do shell script \"mkdir -p /usr/local/bin && ln -sfn \" & quoted form of (item 1 of argv) & \" \
         /usr/local/bin/szn\" with prompt \"Sazanami wants to put the szn command in /usr/local/bin.\" with \
         administrator privileges",
        "end run",
    ]
}

#[cfg(target_os = "macos")]
fn run_privileged(szn: &Path) -> Result<Option<String>> {
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    for line in script() {
        cmd.arg("-e").arg(line);
    }
    let out = cmd.arg(szn).output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // -128: the user cancelled.
        if err.contains("(-128)") {
            return Ok(None);
        }
        bail!("{}", err.trim());
    }
    Ok(Some(format!("{LINK} now runs the szn of this app. Open a new Terminal window to use it.")))
}

#[cfg(not(target_os = "macos"))]
fn run_privileged(_szn: &Path) -> Result<Option<String>> {
    bail!("only on macOS")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_that_go_away_are_refused() {
        assert!(check_place(Path::new("/Applications/Sazanami.app/Contents/MacOS/szn")).is_ok());
        assert!(check_place(Path::new("/Users/a/Apps/Sazanami.app/Contents/MacOS/szn")).is_ok());
        assert!(check_place(Path::new("/Volumes/Sazanami/Sazanami.app/Contents/MacOS/szn")).is_err());
        let moved = "/private/var/folders/x/T/AppTranslocation/1234/d/Sazanami.app/Contents/MacOS/szn";
        assert!(check_place(Path::new(moved)).is_err());
    }

    #[test]
    fn the_path_is_an_argument() {
        let s = script().join("\n");
        assert!(s.contains("quoted form of (item 1 of argv)"));
        assert!(s.contains("with administrator privileges"));
    }
}
