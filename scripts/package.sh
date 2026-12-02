#!/bin/sh
# Run from the repository root.
set -eu
test "$#" -eq 2
binary=$1
archive=$2
test -f "$binary"
test -x "$binary"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
cp "$binary" "$stage/lauren"
chmod 0755 "$stage/lauren"
cp LICENSE ATTRIBUTION.md "$stage/"
tar -czf "$archive" -C "$stage" lauren LICENSE ATTRIBUTION.md
