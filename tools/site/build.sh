#!/bin/sh
# Builds the docs site into the folder given (default: site): docs/GUIDE.md as index.html, with its diagrams.
# Needs pandoc.
set -eu
cd "$(dirname "$0")/../.."
out=${1:-site}
mkdir -p "$out/guide"
cp docs/guide/*.svg "$out/guide/"
cp tools/site/style.css "$out/"
pandoc docs/GUIDE.md -f markdown-implicit_figures -s -o "$out/index.html" \
  --css style.css --include-before-body tools/site/header.html \
  --metadata pagetitle="Sazanami: how it works" -V lang=en
