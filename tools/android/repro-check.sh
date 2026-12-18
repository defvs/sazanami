#!/usr/bin/env bash
# Checks that signed release APKs are reproducible: builds this commit's release APKs unsigned, with the pinned tools
# (android/toolchain.properties), and checks that each signed APK is that build plus a signature, as F-Droid does
# before it publishes ours (docs/ANDROID.md, "Reproducible builds").
#
#   tools/android/repro-check.sh [APK...] [-PsznBuildNumber=N]
#
# APKs: the signed APKs to check (their ABI is read from their name: arm64 or x86_64). Without any, the GitHub
# release's two APKs of the version in Cargo.toml are downloaded. A nightly's APKs need the nightly's build number
# (tools/android/build-number.sh at its commit). Needs what tools/android/build.sh needs, plus apksigcopier
# (pipx install apksigcopier, or apt install apksigcopier) and apksigner (the SDK's build-tools).
set -euo pipefail

die() { echo "repro-check.sh: $*" >&2; exit 1; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$here/../.."
# shellcheck source=../../android/toolchain.properties
. "$root/android/toolchain.properties"

apks=() gradle=()
for a in "$@"; do
    case "$a" in -P*) gradle+=("$a") ;; *) apks+=("$(realpath "$a")") ;; esac
done
command -v apksigcopier >/dev/null || die "apksigcopier not found: pipx install apksigcopier"
[ -n "${ANDROID_HOME:-}" ] || die "set ANDROID_HOME to the Android SDK"
export PATH="$ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION:$PATH"
command -v apksigner >/dev/null || die "no apksigner in $ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION"

if [ ${#apks[@]} -eq 0 ]; then
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
    dl=$(mktemp -d)
    for abi in arm64 x86_64; do
        name="sazanami-v$version-$abi-android.apk"
        echo "repro-check.sh: downloading $name"
        curl -fsSL -A generic-client -o "$dl/$name" \
            "https://github.com/defvs/sazanami/releases/download/v$version/$name"
        apks+=("$dl/$name")
    done
fi

# Every task again, without Gradle's cache: an earlier build's output cannot stand in for this one.
(unset SZN_KEYSTORE; "$here/build.sh" release --rerun-tasks --no-build-cache "${gradle[@]}")

out="$root/android/app/build/outputs/apk/release"
failed=0
for apk in "${apks[@]}"; do
    case "$(basename "$apk")" in
        *arm64*) unsigned="$out/app-arm64-v8a-release-unsigned.apk" ;;
        *x86_64*) unsigned="$out/app-x86_64-release-unsigned.apk" ;;
        *) die "$apk: no ABI (arm64 or x86_64) in its name" ;;
    esac
    if apksigcopier compare "$apk" --unsigned "$unsigned"; then
        echo "OK       $(basename "$apk"): this commit's build plus a signature"
    else
        echo "DIFFERS  $(basename "$apk") from $unsigned (diffoscope shows where)"
        failed=1
    fi
done
exit $failed
