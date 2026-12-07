//! Programs started in the background: `szn daemon` from the app, ffmpeg and ffprobe from the daemon.

use std::process::Command;

/// Starts the program without a console window of its own. On Windows a console program started by one that has no
/// console (the app, a daemon the app started) would otherwise open a window; elsewhere this does nothing.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // winbase.h
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
