# sazanami: the desktop app

A native app (Qt 6, QML) for the node `szn daemon` runs, on Linux, Windows and macOS. It needs Qt 6.5 or later: on
Linux the system's, on Windows and macOS Qt's own packages, shipped inside the downloads.

## Run

It opens the node in the data folder `szn` uses (`--data-dir`, `SZN_DATA_DIR`). When that folder has no node yet, it
sets one up. When that node is not running it offers to start it, with the `szn` beside it or on `PATH`, and stops it
on quit. A login link from `szn ui` on another machine connects to that node instead.

```
sazanami [--data-dir DIR] [--config FILE]
```

WavPack, APE, TAK and TTA files need ffmpeg (`ffmpeg` and `ffprobe` on `PATH`, or the `ffmpeg` and `ffprobe`
settings); FLAC, WAV, AIFF and ALAC do not.

| | Linux | Windows | macOS |
|---|---|---|---|
| Download | `sazanami-<version>-x86_64-linux.tar.gz`: `sazanami` and `szn` | `sazanami-<version>-x86_64-windows.zip`: `sazanami.exe`, `szn.exe`, Qt and the Visual C++ runtime | `sazanami-<version>-arm64-macos.zip`: `Sazanami.app`, with `szn` in `Sazanami.app/Contents/MacOS/` |
| Needs | Qt (below) | nothing | macOS 12 or later on Apple silicon |
| ffmpeg | the system's package | `winget install Gyan.FFmpeg` | `brew install ffmpeg` (the app finds Homebrew's) |
| Data folder | `$XDG_DATA_HOME/sazanami` | `%LOCALAPPDATA%\sazanami` | `~/Library/Application Support/sazanami` |
| Settings (`config.toml`) | `$XDG_CONFIG_HOME/sazanami` | `%APPDATA%\sazanami` | `~/Library/Application Support/sazanami` |

- Windows: the programs are not signed. SmartScreen may warn about the download (More info, Run anyway), and Windows
  Firewall asks whether `szn` may use the network the first time the node starts (allow at least private networks).
  `szn.exe` runs in a terminal; the app starts it without a window.
- macOS: the app is signed ad hoc, not by a registered developer, so macOS refuses it the first time: open it, then
  allow it in System Settings, Privacy & Security (Open Anyway), or remove the download's quarantine with
  `xattr -dr com.apple.quarantine Sazanami.app`. Run `szn` as `Sazanami.app/Contents/MacOS/szn`.
- Linux: Qt's environment variables apply: `QT_SCALE_FACTOR`, `QT_QPA_PLATFORM` (`wayland` or `xcb`).

## Build

```
cargo build --release -p szn-app -p szn-cli
target/release/sazanami [--data-dir DIR] [--config FILE]
```

The build finds Qt by its `qmake` (`qmake6` or `qmake` on `PATH`, or the `QMAKE` variable).

### Linux

| | Arch | Debian 13, Ubuntu 25.04 and later |
|---|---|---|
| Build | `qt6-base qt6-declarative`, `base-devel` | `qt6-base-dev qt6-declarative-dev qt6-declarative-dev-tools qmake6 g++` |
| Run | `qt6-base qt6-declarative` | `qml6-module-qtquick qml6-module-qtquick-controls qml6-module-qtquick-layouts qml6-module-qtquick-templates qml6-module-qtquick-dialogs qml6-module-qtquick-window qml6-module-qtqml-workerscript qml6-module-qtcore` |
| Wayland (niri, Sway, GNOME, KDE) | `qt6-wayland` | `qt6-wayland` |
| Tests (`tools/apptest`) | `python-pillow` | `qml6-module-qttest python3-pil` |

Without `qt6-wayland` the app runs through XWayland, if the compositor has it (niri needs `xwayland-satellite`).

### Windows

Rust for MSVC (`x86_64-pc-windows-msvc`, rustup's default), the Visual Studio 2022 C++ build tools, and Qt 6.5 or
later for MSVC 2022 64-bit (Qt's online installer, or `aqt install-qt windows desktop 6.8.3 win64_msvc2022_64`),
with Qt's `bin` folder on `PATH`. To run the app elsewhere, put Qt beside it:
`windeployqt --release --qmldir crates\szn-app\qml target\release\sazanami.exe` (the downloads are made this way, see
`.github/workflows/build.yml`).

### macOS

The Xcode command line tools, Rust, and Qt 6.5 or later (`brew install qt`, or Qt's installer), with `qmake` on
`PATH`. `target/release/sazanami` runs as it is; the downloads put it and `szn` in an app bundle with Qt's
frameworks (`macdeployqt`, see `.github/workflows/build.yml`).
