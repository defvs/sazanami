#!/usr/bin/env bash
# Builds the Android app.
#
#   tools/android/build.sh [debug|release] [gradle arguments...]
#
# debug (the default): the native library for x86_64 (the emulator), APK in
#   android/app/build/outputs/apk/debug/.
# release: arm64-v8a and x86_64, one APK per ABI, checked for 16 KB page alignment, in
#   android/app/build/outputs/apk/release/. Signed when SZN_KEYSTORE, SZN_KEYSTORE_PASSWORD, SZN_KEY_ALIAS and
#   SZN_KEY_PASSWORD are set, unsigned otherwise.
#
# Needs: ANDROID_HOME (SDK with platform 37.2 and an NDK; ANDROID_NDK_HOME picks one NDK when several are installed),
# a JDK 17 or newer, cargo with the Android targets (rustup target add aarch64-linux-android x86_64-linux-android)
# and cargo-ndk (cargo install cargo-ndk). CARGO and CARGO_TARGET_DIR are honoured. Other ABIs:
# -PsznAbis=arm64-v8a,x86_64.
set -euo pipefail

die() { echo "build.sh: $*" >&2; exit 1; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
project="$here/../../android"

variant="${1:-debug}"; [ $# -gt 0 ] && shift
case "$variant" in
    debug) task=":app:assembleDebug" ;;
    release) task=":app:assembleRelease" ;;
    *) die "usage: build.sh [debug|release] [gradle arguments...]" ;;
esac

[ -n "${ANDROID_HOME:-}" ] || die "set ANDROID_HOME to the Android SDK"
command -v "${CARGO:-cargo}" >/dev/null || die "cargo not found (set CARGO or PATH)"
"${CARGO:-cargo}" ndk --version >/dev/null 2>&1 || die "cargo-ndk not found: cargo install cargo-ndk"

cd "$project"
./gradlew "$task" "$@"
find "$project/app/build/outputs/apk/$variant" -name '*.apk' -print
