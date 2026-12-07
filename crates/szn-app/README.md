# sazanami: the desktop app

A native app (Qt 6, QML) for the node `szn daemon` runs, on Linux, Windows and macOS. It needs Qt 6.8 or later (tested
with 6.8.3 and 6.12): the downloads carry Qt's own build; built from source on Linux, it uses the system's.

## Run

It opens the node in the data folder `szn` uses (`--data-dir`, `SZN_DATA_DIR`). When that folder has no node yet, it
sets one up. When that node is not running it offers to start it, with the `szn` beside it (from an AppImage, a copy
of it: below) or on `PATH`, and stops it on quit. With Settings → "Keep sharing when the window is closed", closing
the window leaves the node running (the app stays in the tray where the desktop has one) and the next start connects
to it; File → Quit stops both.

```
sazanami [--data-dir DIR] [--config FILE]
```

WavPack, APE, TAK and TTA files need ffmpeg (`ffmpeg` and `ffprobe` on `PATH`, or the `ffmpeg` and `ffprobe`
settings); FLAC, WAV, AIFF and ALAC do not.

## Downloads

| | Linux | Windows | macOS |
|---|---|---|---|
| App | `sazanami-<version>-x86_64.AppImage`: the app, `szn` and Qt | `sazanami-<version>-x86_64-windows-setup.exe` (installer), or `…-windows-portable.zip`: `sazanami.exe`, `szn.exe`, Qt and the Visual C++ runtime | `sazanami-<version>-arm64-macos.dmg`: `Sazanami.app`, with `szn` in `Contents/MacOS/` |
| `szn` alone | `szn-<version>-x86_64-linux`, static (musl): any distribution | `szn-<version>-x86_64-windows.exe`, the C runtime linked in | in the app (below) |
| Needs | x86_64 with glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36 and later), X11 or Wayland | Windows 10 or 11, 64-bit | macOS 12 or later on Apple silicon |
| ffmpeg | the system's package | `winget install Gyan.FFmpeg` | `brew install ffmpeg` (the app finds Homebrew's) |
| Data folder | `$XDG_DATA_HOME/sazanami` | `%LOCALAPPDATA%\sazanami` (portable: `data` beside the app) | `~/Library/Application Support/sazanami` |
| Settings (`config.toml`) | `$XDG_CONFIG_HOME/sazanami` | `%APPDATA%\sazanami` (portable: `data`) | `~/Library/Application Support/sazanami` |

Nothing is signed by a registered developer: Windows SmartScreen warns about the downloads (More info, Run anyway)
and macOS blocks the app the first time (below).

### Linux: the AppImage

Make it executable (`chmod +x`) and open it. It carries Qt 6.8 with its X11 and Wayland plugins, and was built on
Ubuntu 22.04 (`packaging/linux/appimage.sh`). Without FUSE (some containers), run it with
`--appimage-extract-and-run`. Qt's environment variables apply: `QT_SCALE_FACTOR`, `QT_QPA_PLATFORM` (`wayland` or
`xcb`).

An AppImage is mounted (at `/tmp/.mount_…`) only while its program runs, and the node may outlive the window. So the
app never starts the `szn` inside the image: before it starts the node it copies that `szn` to `bin/szn` in the data
folder (only when the bytes differ, so a newer AppImage replaces it) and starts the copy (`outside_image` in
`src/conn.rs`; SPEC §10). That copy, or the separate `szn` download, is also the one to run in a terminal.

### Windows

- The installer installs for the current user by default, without administrator rights
  (`%LOCALAPPDATA%\Programs\Sazanami`), or for all users (`C:\Program Files\Sazanami`, with an administrator's
  consent). It adds a Start menu shortcut, `szn` on the `PATH` (a ticked box: the user's `PATH`, or the system's for
  all users) and, if ticked, a desktop shortcut; it uninstalls from Settings, Apps. Uninstalling leaves the node's
  data and settings, which hold its keys.
- Windows Firewall: an install for all users adds the inbound rule "Sazanami (szn)" for `szn.exe` (every network
  profile), and its uninstaller removes it. An install for the current user cannot (that takes an administrator):
  the first time the node listens, Windows asks whether `szn` may accept connections, and allowing it needs an
  administrator's consent. Refused, the node still connects out and downloads, but peers cannot connect in, so it
  shares less.
- Portable: unpack the zip anywhere, a USB stick too. On a FAT or exFAT drive, as most USB sticks come, Windows
  keeps no access lists, so whoever has the drive can read the node's keys; the node takes them as they are and says
  so once in `data\daemon.log` (SPEC §10, private files). The file named `portable` beside `sazanami.exe` keeps
  everything in that folder: the node in `data`, its settings in `data\config.toml`, the app's settings in
  `data\app`, the download folder in `data\downloads` by default, and the root key file written at setup beside the
  programs (move it offline, as always). No shortcut, no `PATH`, no firewall rule. Delete `portable` to use the
  user's profile instead (SPEC §10).
- `szn.exe` runs in a terminal; the app starts it without a window.

### macOS

Open the `.dmg` and drag Sazanami into Applications. The app is signed ad hoc only, so macOS refuses it the first
time: open it, then choose Open Anyway in System Settings, Privacy & Security (or remove the quarantine with
`xattr -dr com.apple.quarantine /Applications/Sazanami.app`).

`szn` in Terminal: in the File menu, choose Install Command Line Tool… It links
`/usr/local/bin/szn` to the `szn` inside the app, asking for an administrator's password (`src/cli_tool.rs`). The
app must run from where it stays (not from the disk image); after moving it, choose the item again. To remove it:
`sudo rm /usr/local/bin/szn`.

## Build

```
cargo build --release -p szn-app -p szn-cli
target/release/sazanami [--data-dir DIR] [--config FILE]
```

The build finds Qt by its `qmake` (`qmake6` or `qmake` on `PATH`, or the `QMAKE` variable).

### Linux

| | Arch | Debian 13, Ubuntu 25.04 and later |
|---|---|---|
| Build | `qt6-base qt6-declarative alsa-lib`, `base-devel` | `qt6-base-dev qt6-declarative-dev qt6-declarative-dev-tools qmake6 g++ libasound2-dev pkg-config` |
| Run | `qt6-base qt6-declarative alsa-lib` | `libasound2t64 qml6-module-qtquick qml6-module-qtquick-controls qml6-module-qtquick-layouts qml6-module-qtquick-templates qml6-module-qtquick-dialogs qml6-module-qtquick-window qml6-module-qtquick-shapes qml6-module-qtqml-workerscript qml6-module-qtcore qml6-module-qt-labs-platform qml6-module-qt-labs-folderlistmodel` |
| Wayland (niri, Sway, GNOME, KDE) | `qt6-wayland` | `qt6-wayland` |
| Tests (`tools/apptest`) | `python-pillow` | `qml6-module-qttest python3-pil` |

Without `qt6-wayland` the app runs through XWayland, if the compositor has it (niri needs `xwayland-satellite`).

### Windows

Rust for MSVC (`x86_64-pc-windows-msvc`, rustup's default), the Visual Studio 2022 C++ build tools, and Qt 6.8 or
later for MSVC 2022 64-bit (Qt's online installer, or `aqt install-qt windows desktop 6.8.3 win64_msvc2022_64`),
with Qt's `bin` folder on `PATH`. To run the app elsewhere, put Qt beside it:
`windeployqt --release --qmldir crates\szn-app\qml target\release\sazanami.exe` (the downloads are made this way, see
`.github/workflows/build.yml`).

### macOS

The Xcode command line tools, Rust, and Qt 6.8 or later (`brew install qt`, or Qt's installer), with `qmake` on
`PATH`. `target/release/sazanami` runs as it is; the downloads put it and `szn` in an app bundle with Qt's
frameworks (`macdeployqt`, see `.github/workflows/build.yml`).

## Playing

The app plays through the system's default output: on Linux through ALSA, which PipeWire and PulseAudio serve
(`alsa-lib` is all it needs, no Qt Multimedia); on Windows through WASAPI; on macOS through CoreAudio. A track plays
at its own sample rate when the output takes it, else resampled to the output's. When there is no output device, or
the device goes away while playing, it plays on silently at real time (the player shows no output), and the next
track started tries the device again. `SZN_AUDIO_OUTPUT=none` plays silently even with a device (tests, CI).
