#!/usr/bin/env bash
# Builds the Android app.
#
#   tools/android/build.sh [debug|release] [gradle arguments...]
#
# debug (the default): the native library for x86_64 (the emulator), APK in
#   android/app/build/outputs/apk/debug/.
# release: arm64-v8a and x86_64, one APK per ABI (and a universal one, never published), checked for 16 KB page
#   alignment, in android/app/build/outputs/apk/release/. Signed when SZN_KEYSTORE, SZN_KEYSTORE_PASSWORD,
#   SZN_KEY_ALIAS and SZN_KEY_PASSWORD are set, unsigned otherwise. Built with the tools in
#   android/toolchain.properties, so that the APKs match CI's and F-Droid's byte for byte (docs/ANDROID.md,
#   "Reproducible builds"): this script installs that Rust (rustup) when it is missing; the build stops on another
#   cargo-ndk, NDK or JDK.
#
# Needs: ANDROID_HOME (SDK with platform 37.2 and the NDK of android/toolchain.properties; ANDROID_NDK_HOME picks
# another NDK for debug builds), a JDK 17 or newer (21 for release builds), rustup or cargo with the Android targets
# (rustup target add aarch64-linux-android x86_64-linux-android) and cargo-ndk (cargo install cargo-ndk --locked
# --version 4.1.2). CARGO and CARGO_TARGET_DIR are honoured (CARGO for debug builds). Other ABIs:
# -PsznAbis=arm64-v8a,x86_64. Nightly version codes: -PsznBuildNumber=$(tools/android/build-number.sh).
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

# shellcheck source=../../android/toolchain.properties
. "$project/toolchain.properties"
[ -n "${ANDROID_HOME:-}" ] || die "set ANDROID_HOME to the Android SDK"
if [ -z "${ANDROID_NDK_HOME:-}" ] && [ -d "$ANDROID_HOME/ndk/$NDK_VERSION" ]; then
    export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$NDK_VERSION"
fi
rustup="$(command -v rustup || echo "${CARGO_HOME:-$HOME/.cargo}/bin/rustup")"
if [ "$variant" = release ] && [ -x "$rustup" ] && ! "$rustup" which --toolchain "$RUST_VERSION" cargo >/dev/null 2>&1
then
    echo "build.sh: installing Rust $RUST_VERSION (android/toolchain.properties)" >&2
    "$rustup" toolchain install "$RUST_VERSION" --profile minimal --target aarch64-linux-android,x86_64-linux-android
fi
command -v "${CARGO:-cargo}" >/dev/null || die "cargo not found (set CARGO or PATH)"
"${CARGO:-cargo}" ndk --version >/dev/null 2>&1 ||
    die "cargo-ndk not found: cargo install cargo-ndk --locked --version $CARGO_NDK_VERSION"

cd "$project"
./gradlew "$task" "$@"
find "$project/app/build/outputs/apk/$variant" -name '*.apk' -print
