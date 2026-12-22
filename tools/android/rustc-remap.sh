#!/bin/sh
# Cargo's RUSTC_WRAPPER for Android release builds (android/app/build.gradle.kts sets it): runs rustc with the build's
# own folders mapped out of what it writes, so that panic messages name /cargo/registry/..., /szn/crates/... and
# /szn/target/... on any machine (docs/ANDROID.md, "Reproducible builds"). These flags go here rather than in
# RUSTFLAGS because Cargo puts RUSTFLAGS in its file names, and an LTO build links the crates in the order of those
# names: folders that differ would change the library's layout.
#
#   SZN_REMAP_CARGO_HOME=<cargo home> SZN_REMAP_WORKSPACE=<repository> [SZN_REMAP_TARGET=<CARGO_TARGET_DIR>]
set -eu
rustc="$1"
shift
set -- "$@" "--remap-path-prefix=$SZN_REMAP_CARGO_HOME=/cargo" "--remap-path-prefix=$SZN_REMAP_WORKSPACE=/szn"
# The last matching prefix wins: the target folder may be inside the repository.
if [ -n "${SZN_REMAP_TARGET:-}" ]; then
    set -- "$@" "--remap-path-prefix=$SZN_REMAP_TARGET=/szn/target"
fi
exec "$rustc" "$@"
