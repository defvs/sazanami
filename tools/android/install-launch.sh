#!/usr/bin/env bash
# Installs an APK on a device or emulator and starts the app.
#
#   tools/android/install-launch.sh [apk] [-- am start arguments...]
#
# apk: default the debug APK (android/app/build/outputs/apk/debug/app-debug.apk). The device: ANDROID_SERIAL, or
# the only one adb sees (an emulator on port P is emulator-P). Set SZN_FRESH=1 to uninstall first (a fresh install:
# no identity, no data). Arguments after -- go to `am start`, e.g. the debug build's hooks:
#   -- --es szn.newIdentity Name      create an identity (key file in the app's files), start the node, set the name
#   -- --es szn.connect <multiaddr>   connect the node to a peer
#   -- --es szn.theme dark            system|light|dark
#   -- --es szn.dynamic false         dynamic colour on or off
#   -- --es szn.tab downloads         library|downloads|settings
set -euo pipefail

die() { echo "install-launch.sh: $*" >&2; exit 1; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[ -n "${ANDROID_HOME:-}" ] || die "set ANDROID_HOME to the Android SDK"
ADB="$ANDROID_HOME/platform-tools/adb"
AAPT="$(find "$ANDROID_HOME/build-tools" -maxdepth 2 -name aapt2 2>/dev/null | sort -V | tail -1)"

apk="$here/../../android/app/build/outputs/apk/debug/app-debug.apk"
if [ $# -gt 0 ] && [ "$1" != "--" ]; then apk="$1"; shift; fi
[ $# -gt 0 ] && [ "$1" = "--" ] && shift
[ -f "$apk" ] || die "no APK at $apk (build it with tools/android/build.sh)"

package="$("$AAPT" dump packagename "$apk")"
"$ADB" wait-for-device
if [ "${SZN_FRESH:-0}" = "1" ]; then
    "$ADB" uninstall "$package" >/dev/null 2>&1 || true
fi
"$ADB" install -r "$apk"
"$ADB" shell am start -W -n "$package/io.github.defvs.sazanami.core.MainActivity" "$@"
