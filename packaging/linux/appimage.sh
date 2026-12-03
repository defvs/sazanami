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
install -Dm755 "$szn" "$dir/usr/bin/szn"
install -Dm644 packaging/linux/sazanami.desktop "$dir/usr/share/applications/sazanami.desktop"
install -Dm644 crates/szn-daemon/ui/icon.png "$dir/usr/share/icons/hicolor/64x64/apps/sazanami.png"
install -Dm644 README.md "$dir/usr/share/doc/sazanami/README.md"
install -Dm644 LICENSE "$dir/usr/share/doc/sazanami/LICENSE"

# The tools run without FUSE (inside containers too).
export APPIMAGE_EXTRACT_AND_RUN=1
export QMAKE="$qmake"
export QML_SOURCES_PATHS="$PWD/crates/szn-app/qml"
export EXTRA_PLATFORM_PLUGINS="libqwayland-egl.so;libqwayland-generic.so"
# szn is static (musl): nothing to bundle for it.
"$tools/linuxdeploy-x86_64.AppImage" --appdir "$dir" --executable "$dir/usr/bin/sazanami" \
  --desktop-file "$dir/usr/share/applications/sazanami.desktop" \
  --icon-file "$dir/usr/share/icons/hicolor/64x64/apps/sazanami.png" --plugin qt
# Qt's SQL drivers come with QtQuick.LocalStorage, which the app does not use, and load libraries that are not there.
rm -rf "$dir/usr/plugins/sqldrivers"
ARCH=x86_64 "$tools/appimagetool-x86_64.AppImage" --no-appstream "$dir" "$out"
