#!/bin/sh
set -eu
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT HUP INT TERM
cp "${1:?binary required}" "$root/test-binary"
sh scripts/package.sh "$root/test-binary" "$root/lauren.tar.gz"
touch -t 200101010000 "$root/test-binary"
sh scripts/package.sh "$root/test-binary" "$root/rebuilt.tar.gz"
cmp "$root/lauren.tar.gz" "$root/rebuilt.tar.gz"
printf '%s\n' ATTRIBUTION.md DEPENDENCY-LICENSES.txt LICENSE lauren > "$root/expected"
tar -tzf "$root/lauren.tar.gz" | LC_ALL=C sort > "$root/actual"
diff -u "$root/expected" "$root/actual"
tar -xzOf "$root/lauren.tar.gz" ATTRIBUTION.md > "$root/attribution"
cmp ATTRIBUTION.md "$root/attribution"
tar -xzOf "$root/lauren.tar.gz" LICENSE > "$root/license"
cmp LICENSE "$root/license"
tar -xzOf "$root/lauren.tar.gz" DEPENDENCY-LICENSES.txt > "$root/dependency-licenses"
cmp DEPENDENCY-LICENSES.txt "$root/dependency-licenses"
mkdir "$root/extracted"
tar -xzf "$root/lauren.tar.gz" -C "$root/extracted"
test -x "$root/extracted/lauren"
test "$("$root/extracted/lauren" --version)" = "$("$root/test-binary" --version)"
