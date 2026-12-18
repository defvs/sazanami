#!/usr/bin/env bash
# Prints the Android build number of a commit (HEAD by default): the commits on its first-parent line since the
# commit that last changed the version code in Cargo.toml (docs/ANDROID.md, "Version codes"). Nightly and CI builds
# pass it as -PsznBuildNumber, so that each installs over the one before; releases build with 0.
#
#   tools/android/build-number.sh [commit]
#
# Needs the whole history: a shallow clone would give a wrong number.
set -euo pipefail

die() { echo "build-number.sh: $*" >&2; exit 1; }
rev="${1:-HEAD}"
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

[ "$(git rev-parse --is-shallow-repository)" = false ] || die "a shallow clone: fetch the whole history"
base=$(git log -1 --format=%H -G'^version-code = ' "$rev" -- Cargo.toml)
[ -n "$base" ] || die "no commit sets version-code in Cargo.toml"
git rev-list --count --first-parent "$base..$rev"
