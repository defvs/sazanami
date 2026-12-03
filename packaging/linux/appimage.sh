#!/bin/bash
# Makes the Linux AppImage: the app and szn, with the Qt the app was built against (Qt's own build, not the
# system's), its plugins (X11 and Wayland) and the QML modules the app imports. Built on Ubuntu 22.04 by
# .github/workflows/build.yml, so it runs on systems with glibc 2.35 or later.
#
#   packaging/linux/appimage.sh <sazanami> <szn> <qmake> <tools folder> <output .AppImage>
#
# The tools folder holds linuxdeploy-x86_64.AppImage, linuxdeploy-plugin-qt-x86_64.AppImage and
# appimagetool-x86_64.AppImage. Run from the repository's root.
set -euo pipefail
app=$1 szn=$2 qmake=$3 tools=$4 out=$5

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
dir="$work/AppDir"
install -Dm755 "$app" "$dir/usr/bin/sazanami"
install -Dm644 packaging/linux/sazanami.desktop "$dir/usr/share/applications/sazanami.desktop"
install -Dm644 crates/szn-daemon/ui/icon.png "$dir/usr/share/icons/hicolor/64x64/apps/sazanami.png"
install -Dm644 README.md "$dir/usr/share/doc/sazanami/README.md"
install -Dm644 LICENSE "$dir/usr/share/doc/sazanami/LICENSE"

# The tools run without FUSE (inside containers too).
export APPIMAGE_EXTRACT_AND_RUN=1
export QMAKE="$qmake"
# The app's Qt libraries, found where qmake's Qt has them (the binary has no path to them).
export LD_LIBRARY_PATH="$("$qmake" -query QT_INSTALL_LIBS)${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export QML_SOURCES_PATHS="$PWD/crates/szn-app/qml"
# X11 (xcb) comes by default; Wayland; offscreen, for runs without a display.
export EXTRA_PLATFORM_PLUGINS="libqwayland-egl.so;libqwayland-generic.so;libqoffscreen.so"
# Qt's Wayland client plugins, which linuxdeploy's Qt plugin leaves out: without the shell integration (xdg-shell) the
# app opens no window on Wayland. Decorations, and the EGL buffer integration, come with it; linuxdeploy brings what
# they load (--deploy-deps-only).
plugins=$("$qmake" -query QT_INSTALL_PLUGINS)
extra=()
for p in wayland-shell-integration wayland-decoration-client wayland-graphics-integration-client; do
  mkdir -p "$dir/usr/plugins"
  cp -r "$plugins/$p" "$dir/usr/plugins/"
  extra+=(--deploy-deps-only "$dir/usr/plugins/$p")
done
"$tools/linuxdeploy-x86_64.AppImage" --appdir "$dir" --executable "$dir/usr/bin/sazanami" "${extra[@]}" \
  --desktop-file "$dir/usr/share/applications/sazanami.desktop" \
  --icon-file "$dir/usr/share/icons/hicolor/64x64/apps/sazanami.png" --plugin qt
# Qt's SQL drivers come with QtQuick.LocalStorage, which the app does not use, and load libraries that are not there.
rm -rf "$dir/usr/plugins/sqldrivers"
# szn is static (musl): it needs nothing bundled, and goes in after linuxdeploy, which would give it a library path
# (patchelf), and that breaks a static program.
install -Dm755 "$szn" "$dir/usr/bin/szn"
cmp "$szn" "$dir/usr/bin/szn"
ARCH=x86_64 "$tools/appimagetool-x86_64.AppImage" --no-appstream "$dir" "$out"
