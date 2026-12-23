#!/usr/bin/env bash
# Fills a release-notes template (nightly-notes.md, or the one release.yml builds from it): {sha} becomes the
# commit's short hash, and {file:<pattern>} the name of the one download in <dist> that matches the pattern. Fails
# when a pattern matches none or several, so the notes never name a file that is not there.
# Usage: packaging/fill-notes.sh <template> <sha> <dist>
set -euo pipefail
shopt -s nullglob
tpl=$1 sha=$2 dist=$3
out=$(<"$tpl")
out=${out//"{sha}"/${sha:0:7}}
while [[ $out =~ \{file:([^}]+)\} ]]; do
    pat=${BASH_REMATCH[1]}
    # shellcheck disable=SC2206 # the pattern is a glob on purpose
    found=("$dist"/$pat)
    if [[ ${#found[@]} -ne 1 ]]; then
        echo "fill-notes: '$pat' matches ${#found[@]} files in $dist" >&2
        exit 1
    fi
    out=${out//"{file:$pat}"/${found[0]##*/}}
done
printf '%s\n' "$out"
