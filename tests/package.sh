#!/bin/sh
set -eu
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT HUP INT TERM
cp "${1:?binary required}" "$root/test-binary"
sh scripts/package.sh "$root/test-binary" "$root/lauren.tar.gz"
sleep 1
cp "$1" "$root/fresh-binary"
python3 - "$root/test-binary" "$root/fresh-binary" <<'PYTHON'
import os
import sys
assert os.stat(sys.argv[1]).st_mtime_ns != os.stat(sys.argv[2]).st_mtime_ns
PYTHON
sh scripts/package.sh "$root/fresh-binary" "$root/rebuilt.tar.gz"
cmp "$root/lauren.tar.gz" "$root/rebuilt.tar.gz"
printf '%s\n' ATTRIBUTION.md DEPENDENCY-LICENSES.txt LICENSE LICENSES/Astryx-MIT.txt lauren > "$root/expected"
tar -tzf "$root/lauren.tar.gz" | LC_ALL=C sort > "$root/actual"
diff -u "$root/expected" "$root/actual"
tar -xzOf "$root/lauren.tar.gz" ATTRIBUTION.md > "$root/attribution"
cmp ATTRIBUTION.md "$root/attribution"
tar -xzOf "$root/lauren.tar.gz" LICENSE > "$root/license"
cmp LICENSE "$root/license"
tar -xzOf "$root/lauren.tar.gz" LICENSES/Astryx-MIT.txt > "$root/astryx-license"
cmp LICENSES/Astryx-MIT.txt "$root/astryx-license"
tar -xzOf "$root/lauren.tar.gz" DEPENDENCY-LICENSES.txt > "$root/dependency-licenses"
cmp DEPENDENCY-LICENSES.txt "$root/dependency-licenses"
mkdir "$root/extracted"
tar -xzf "$root/lauren.tar.gz" -C "$root/extracted"
test -x "$root/extracted/lauren"
test "$("$root/extracted/lauren" --version)" = "$("$root/test-binary" --version)"
