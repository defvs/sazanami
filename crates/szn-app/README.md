# sazanami: the desktop app

A native app (Qt 6, QML) for the node `szn daemon` runs. It needs Qt 6.5 or later, linked from the system.

## Packages

| | Arch | Debian 13, Ubuntu 25.04 and later |
|---|---|---|
| Build | `qt6-base qt6-declarative alsa-lib`, `base-devel` | `qt6-base-dev qt6-declarative-dev qt6-declarative-dev-tools qmake6 g++ libasound2-dev pkg-config` |
| Run | `qt6-base qt6-declarative alsa-lib` | `libasound2t64 qml6-module-qtquick qml6-module-qtquick-controls qml6-module-qtquick-layouts qml6-module-qtquick-templates qml6-module-qtquick-dialogs qml6-module-qtquick-window qml6-module-qtquick-shapes qml6-module-qtqml-workerscript qml6-module-qtcore qml6-module-qt-labs-platform qml6-module-qt-labs-folderlistmodel` |
| Wayland (niri, Sway, GNOME, KDE) | `qt6-wayland` | `qt6-wayland` |
| Tests (`tools/apptest`) | `python-pillow` | `qml6-module-qttest python3-pil` |

Without `qt6-wayland` the app runs through XWayland, if the compositor has it (niri needs `xwayland-satellite`).

## Build and run

```
cargo build --release -p szn-app -p szn-cli
target/release/sazanami [--data-dir DIR] [--config FILE]
```

It opens the node in the data folder `szn` uses (`--data-dir`, `SZN_DATA_DIR`). When that folder has no node yet, it
sets one up. When that node is not running it offers to start it, with the `szn` beside it or on `PATH`, and stops it
on quit. With Settings → "Keep sharing when the window is closed", closing the window leaves the node running (the
app stays in the tray where the desktop has one) and the next start connects to it; File → Quit stops both.

Qt's environment variables apply: `QT_SCALE_FACTOR`, `QT_QPA_PLATFORM` (`wayland` or `xcb`).

## Playing

The app plays through the system's default output: on Linux through ALSA, which PipeWire and PulseAudio serve
(`alsa-lib` is all it needs, no Qt Multimedia); on Windows through WASAPI; on macOS through CoreAudio. A track plays
at its own sample rate when the output takes it, else resampled to the output's. When there is no output device, or
the device goes away while playing, it plays on silently at real time (the player shows no output), and the next
track started tries the device again. `SZN_AUDIO_OUTPUT=none` plays silently even with a device (tests, CI).
